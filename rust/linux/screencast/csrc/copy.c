/* Copies a desktop picture on the GPU, so that the compositor gets its buffer back at once. The
 * copy waits for the compositor's drawing, and the compositor's next drawing for the copy, both on
 * the GPU: no thread waits here. The copies have the layout of the original, which the encoder's
 * GPU is known to read. */
#define VK_NO_PROTOTYPES
#include "picture.h"
#include <stdbool.h>
#include <dlfcn.h>
#include <drm_fourcc.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>
#include <vulkan/vulkan_core.h>

/* The newest picture, the one the stream repeats, the pointer's and those in the encoder. */
#define COPIES 8
/* As many buffers as a cast may have. */
#define SOURCES 16
#define NVIDIA 0x10de
#define PATIENCE_NS 1000000000ull

#define INSTANCE(X) X(DestroyInstance) X(EnumeratePhysicalDevices) X(GetPhysicalDeviceProperties2) \
	X(GetPhysicalDeviceQueueFamilyProperties) X(GetPhysicalDeviceMemoryProperties) X(CreateDevice) X(GetDeviceProcAddr) \
	X(EnumerateDeviceExtensionProperties) X(GetPhysicalDeviceFormatProperties2) X(GetPhysicalDeviceImageFormatProperties2)
#define DEVICE(X) X(DestroyDevice) X(GetDeviceQueue) X(CreateImage) X(DestroyImage) X(GetImageMemoryRequirements) \
	X(AllocateMemory) X(FreeMemory) X(BindImageMemory) X(GetImageSubresourceLayout) X(GetMemoryFdKHR) \
	X(GetMemoryFdPropertiesKHR) X(CreateCommandPool) X(DestroyCommandPool) X(AllocateCommandBuffers) \
	X(BeginCommandBuffer) X(EndCommandBuffer) X(CmdPipelineBarrier) X(CmdCopyImage) X(CreateSemaphore) \
	X(DestroySemaphore) X(ImportSemaphoreFdKHR) X(GetSemaphoreFdKHR) X(CreateFence) X(DestroyFence) \
	X(WaitForFences) X(ResetFences) X(QueueSubmit)

struct image { VkImage image; VkDeviceMemory memory; };
struct source { struct image image; uint64_t id, used; };
struct slot {
	struct image image;
	int fd;
	uint32_t offsets[PLANES], strides[PLANES];
	VkCommandBuffer commands;
	VkSemaphore wait, done;
	VkFence fence;
	atomic_bool busy;
	bool submitted;
};
struct rl_copy {
	void *library;
	VkInstance instance;
	VkPhysicalDevice gpu;
	VkDevice device;
	VkQueue queue;
	uint32_t family;
	VkPhysicalDeviceMemoryProperties memory;
	VkCommandPool pool;
	uint32_t width, height, fourcc, planes;
	uint64_t modifier, count;
	struct slot slots[COPIES];
	struct source sources[SOURCES];
#define X(name) PFN_vk##name name;
	INSTANCE(X) DEVICE(X)
#undef X
};

static VkFormat format(uint32_t fourcc)
{
	switch (fourcc) {
	case DRM_FORMAT_XRGB8888: case DRM_FORMAT_ARGB8888: return VK_FORMAT_B8G8R8A8_UNORM;
	case DRM_FORMAT_XBGR8888: case DRM_FORMAT_ABGR8888: return VK_FORMAT_R8G8B8A8_UNORM;
	case DRM_FORMAT_XRGB2101010: case DRM_FORMAT_ARGB2101010: return VK_FORMAT_A2R10G10B10_UNORM_PACK32;
	case DRM_FORMAT_XBGR2101010: case DRM_FORMAT_ABGR2101010: return VK_FORMAT_A2B10G10R10_UNORM_PACK32;
	default: return VK_FORMAT_UNDEFINED;
	}
}
static bool no(const char **why, const char *reason)
{
	*why = reason;
	return false;
}

static bool same_gpu(struct rl_copy *c, VkPhysicalDevice gpu, dev_t node, uint32_t *vendor)
{
	VkPhysicalDeviceDrmPropertiesEXT drm = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT };
	VkPhysicalDeviceProperties2 all = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, .pNext = &drm };
	c->GetPhysicalDeviceProperties2(gpu, &all);
	*vendor = all.properties.vendorID;
	return drm.hasRender && drm.renderMajor == (int64_t)major(node) && drm.renderMinor == (int64_t)minor(node);
}

static bool open_device(struct rl_copy *c, int node, const char **why)
{
	static const char *const extensions[] = {
		VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME, VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME,
		VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME, VK_KHR_EXTERNAL_SEMAPHORE_FD_EXTENSION_NAME,
		VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME };
	enum { WANTED = sizeof(extensions) / sizeof(*extensions) };
	struct stat file;
	if (node < 0 || fstat(node, &file)) return no(why, "the GPU cannot be opened");
	if (!(c->library = dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL))) return no(why, "Vulkan is missing");
	PFN_vkGetInstanceProcAddr get = (PFN_vkGetInstanceProcAddr)dlsym(c->library, "vkGetInstanceProcAddr");
	PFN_vkCreateInstance create = get ? (PFN_vkCreateInstance)get(NULL, "vkCreateInstance") : NULL;
	if (!create || create(&(VkInstanceCreateInfo){ .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
		.pApplicationInfo = &(VkApplicationInfo){ .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
			.pApplicationName = "Rubylight", .apiVersion = VK_API_VERSION_1_2 } }, NULL, &c->instance) != VK_SUCCESS)
		return no(why, "Vulkan does not start");
#define X(name) if (!(c->name = (PFN_vk##name)get(c->instance, "vk" #name))) return no(why, "Vulkan is too old");
	INSTANCE(X)
#undef X
	VkPhysicalDevice gpus[16];
	uint32_t n = 16, vendor = 0;
	if (c->EnumeratePhysicalDevices(c->instance, &n, gpus) < 0) return no(why, "Vulkan finds no GPU");
	for (uint32_t i = 0; i < n && !c->gpu; i++) if (same_gpu(c, gpus[i], file.st_rdev, &vendor)) c->gpu = gpus[i];
	if (!c->gpu) return no(why, "Vulkan does not know this GPU");
	/* KWin does without the buffers' own fences there, and the timelines are not tried yet. */
	if (vendor == NVIDIA) return no(why, "not used with NVIDIA's driver");
	uint32_t have = 0, found = 0;
	c->EnumerateDeviceExtensionProperties(c->gpu, NULL, &have, NULL);
	VkExtensionProperties *names = calloc(have ? have : 1, sizeof(*names));
	if (names && c->EnumerateDeviceExtensionProperties(c->gpu, NULL, &have, names) >= 0)
		for (uint32_t i = 0; i < have; i++)
			for (int j = 0; j < WANTED; j++) found += !strcmp(names[i].extensionName, extensions[j]);
	free(names);
	if (found < WANTED) return no(why, "the graphics driver cannot share such copies");
	VkQueueFamilyProperties families[16];
	n = 16;
	c->GetPhysicalDeviceQueueFamilyProperties(c->gpu, &n, families);
	/* Beside the game's graphics where the GPU has such a queue, else with them. */
	c->family = UINT32_MAX;
	for (uint32_t i = 0; i < n; i++) {
		if (!(families[i].queueFlags & VK_QUEUE_COMPUTE_BIT)) continue;
		if (c->family == UINT32_MAX || !(families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT)) c->family = i;
	}
	if (c->family == UINT32_MAX) return no(why, "the GPU has no queue for copies");
	const float weight = 1;
	if (c->CreateDevice(c->gpu, &(VkDeviceCreateInfo){ .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
		.queueCreateInfoCount = 1, .pQueueCreateInfos = &(VkDeviceQueueCreateInfo){
			.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = c->family, .queueCount = 1, .pQueuePriorities = &weight },
		.enabledExtensionCount = WANTED, .ppEnabledExtensionNames = extensions }, NULL, &c->device) != VK_SUCCESS)
		return no(why, "the graphics driver gives no device");
#define X(name) if (!(c->name = (PFN_vk##name)c->GetDeviceProcAddr(c->device, "vk" #name))) return no(why, "the graphics driver is too old");
	DEVICE(X)
#undef X
	c->GetDeviceQueue(c->device, c->family, 0, &c->queue);
	c->GetPhysicalDeviceMemoryProperties(c->gpu, &c->memory);
	if (c->CreateCommandPool(c->device, &(VkCommandPoolCreateInfo){ .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = c->family }, NULL, &c->pool) != VK_SUCCESS)
		return no(why, "the graphics driver gives no memory");
	return true;
}

/* Asked before the driver gets a picture. It may crash on a layout it does not know, as Mesa's does on
 * Intel, and there are layouts it reads but does not write. */
static bool can_copy(struct rl_copy *c, const char **why)
{
	static const struct { VkImageUsageFlags usage; VkFormatFeatureFlags feature; VkExternalMemoryFeatureFlags share; const char *cannot; } ways[] = {
		{ VK_IMAGE_USAGE_TRANSFER_SRC_BIT, VK_FORMAT_FEATURE_TRANSFER_SRC_BIT, VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT,
			"the graphics driver does not copy from the layout of the desktop's pictures" },
		{ VK_IMAGE_USAGE_TRANSFER_DST_BIT, VK_FORMAT_FEATURE_TRANSFER_DST_BIT, VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT,
			"the graphics driver does not copy into the layout of the desktop's pictures" } };
	VkDrmFormatModifierPropertiesListEXT list = { .sType = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT };
	VkFormatProperties2 all = { .sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2, .pNext = &list };
	VkDrmFormatModifierPropertiesEXT layout = { 0 };
	if (c->modifier == DRM_FORMAT_MOD_INVALID) return no(why, "the desktop does not name the layout of its pictures");
	c->GetPhysicalDeviceFormatProperties2(c->gpu, format(c->fourcc), &all);
	list.pDrmFormatModifierProperties = calloc(list.drmFormatModifierCount + 1, sizeof(layout));
	if (!list.pDrmFormatModifierProperties) return no(why, "no memory");
	c->GetPhysicalDeviceFormatProperties2(c->gpu, format(c->fourcc), &all);
	for (uint32_t i = 0; i < list.drmFormatModifierCount; i++)
		if (list.pDrmFormatModifierProperties[i].drmFormatModifier == c->modifier) layout = list.pDrmFormatModifierProperties[i];
	free(list.pDrmFormatModifierProperties);
	if (!layout.drmFormatModifierPlaneCount) return no(why, "the graphics driver does not know the layout of the desktop's pictures");
	if (layout.drmFormatModifierPlaneCount != c->planes) return no(why, "the graphics driver expects another number of planes");
	for (int i = 0; i < 2; i++) {
		VkExternalImageFormatProperties shared = { .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES };
		VkImageFormatProperties2 can = { .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2, .pNext = &shared };
		const VkPhysicalDeviceImageDrmFormatModifierInfoEXT how = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_DRM_FORMAT_MODIFIER_INFO_EXT,
			.drmFormatModifier = c->modifier, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
		const VkPhysicalDeviceExternalImageFormatInfo outside = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO,
			.pNext = &how, .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
		if (!(layout.drmFormatModifierTilingFeatures & ways[i].feature) ||
		    c->GetPhysicalDeviceImageFormatProperties2(c->gpu, &(VkPhysicalDeviceImageFormatInfo2){ .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
			.pNext = &outside, .format = format(c->fourcc), .type = VK_IMAGE_TYPE_2D, .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
			.usage = ways[i].usage }, &can) != VK_SUCCESS ||
		    !(shared.externalMemoryProperties.externalMemoryFeatures & ways[i].share)) return no(why, ways[i].cannot);
		if (can.imageFormatProperties.maxExtent.width < c->width || can.imageFormatProperties.maxExtent.height < c->height)
			return no(why, "the pictures are too large for a copy");
	}
	return true;
}

static void drop_image(struct rl_copy *c, struct image *i)
{
	if (i->image) c->DestroyImage(c->device, i->image, NULL);
	if (i->memory) c->FreeMemory(c->device, i->memory, NULL);
	*i = (struct image){ 0 };
}
/* The GPU's own memory. A linear picture is one that a CPU may read, where the GPU has such memory. */
static int memory_type(const struct rl_copy *c, uint32_t allowed)
{
	const VkMemoryPropertyFlags own = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, read = own | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;
	int best = -1, points = -1;
	for (uint32_t i = 0; i < c->memory.memoryTypeCount; i++) {
		const VkMemoryPropertyFlags has = c->memory.memoryTypes[i].propertyFlags;
		const int worth = c->modifier == DRM_FORMAT_MOD_LINEAR && (has & read) == read ? 2 : has & own ? 1 : 0;
		if (allowed >> i & 1 && worth > points) best = (int)i, points = worth;
	}
	return best;
}
/* `next` says how the layout comes about. The memory is `from`'s, or new and to be shared if -1. */
static bool make_image(struct rl_copy *c, struct image *i, const void *next, VkImageUsageFlags usage, int from)
{
	const VkExternalMemoryHandleTypeFlagBits dmabuf = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
	VkMemoryRequirements needs;
	if (c->CreateImage(c->device, &(VkImageCreateInfo){ .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.pNext = &(VkExternalMemoryImageCreateInfo){ .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO, .pNext = next, .handleTypes = dmabuf },
		.imageType = VK_IMAGE_TYPE_2D, .format = format(c->fourcc), .extent = { c->width, c->height, 1 }, .mipLevels = 1, .arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT, .usage = usage }, NULL, &i->image) != VK_SUCCESS) return false;
	c->GetImageMemoryRequirements(c->device, i->image, &needs);
	VkMemoryDedicatedAllocateInfo own = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, .image = i->image };
	VkExportMemoryAllocateInfo exported = { .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO, .pNext = &own, .handleTypes = dmabuf };
	VkImportMemoryFdInfoKHR imported = { .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR, .pNext = &own, .handleType = dmabuf, .fd = -1 };
	uint32_t allowed = needs.memoryTypeBits;
	if (from >= 0) {
		VkMemoryFdPropertiesKHR usable = { .sType = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR };
		if (c->GetMemoryFdPropertiesKHR(c->device, dmabuf, from, &usable) != VK_SUCCESS) return false;
		allowed &= usable.memoryTypeBits;
	}
	const int type = memory_type(c, allowed);
	if (type < 0 || (from >= 0 && (imported.fd = fcntl(from, F_DUPFD_CLOEXEC, 3)) < 0)) return false;
	if (c->AllocateMemory(c->device, &(VkMemoryAllocateInfo){ .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.pNext = from >= 0 ? (const void *)&imported : &exported, .allocationSize = needs.size, .memoryTypeIndex = (uint32_t)type }, NULL, &i->memory) != VK_SUCCESS) {
		if (imported.fd >= 0) close(imported.fd);
		return false;
	}
	return c->BindImageMemory(c->device, i->image, i->memory, 0) == VK_SUCCESS;
}

static bool open_slot(struct rl_copy *c, struct slot *s)
{
	const VkExternalSemaphoreHandleTypeFlagBits file = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
	const VkImageDrmFormatModifierListCreateInfoEXT layout = { .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_LIST_CREATE_INFO_EXT,
		.drmFormatModifierCount = 1, .pDrmFormatModifiers = &c->modifier };
	const VkSemaphoreCreateInfo plain = { .sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO };
	if (!make_image(c, &s->image, &layout, VK_IMAGE_USAGE_TRANSFER_DST_BIT, -1)) return false;
	for (uint32_t i = 0; i < c->planes; i++) {
		VkSubresourceLayout at;
		c->GetImageSubresourceLayout(c->device, s->image.image, &(VkImageSubresource){ .aspectMask = VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT << i }, &at);
		s->offsets[i] = (uint32_t)at.offset;
		s->strides[i] = (uint32_t)at.rowPitch;
	}
	return c->GetMemoryFdKHR(c->device, &(VkMemoryGetFdInfoKHR){ .sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
			.memory = s->image.memory, .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT }, &s->fd) == VK_SUCCESS &&
		c->AllocateCommandBuffers(c->device, &(VkCommandBufferAllocateInfo){ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
			.commandPool = c->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 }, &s->commands) == VK_SUCCESS &&
		c->CreateSemaphore(c->device, &plain, NULL, &s->wait) == VK_SUCCESS &&
		c->CreateSemaphore(c->device, &(VkSemaphoreCreateInfo){ .sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
			.pNext = &(VkExportSemaphoreCreateInfo){ .sType = VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO, .handleTypes = file } }, NULL, &s->done) == VK_SUCCESS &&
		c->CreateFence(c->device, &(VkFenceCreateInfo){ .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO }, NULL, &s->fence) == VK_SUCCESS;
}

/* The copy binds one memory for all planes. */
static bool one_buffer(const struct rl_cast_picture *p)
{
	struct stat first, other;
	if (fstat(p->fds[0], &first)) return false;
	for (uint32_t i = 1; i < p->planes; i++)
		if (fstat(p->fds[i], &other) || other.st_dev != first.st_dev || other.st_ino != first.st_ino) return false;
	return true;
}
/* The compositor's few buffers come again and again. */
static struct source *find_source(struct rl_copy *c, const struct rl_cast_picture *p, const char **why)
{
	struct source *place = &c->sources[0];
	for (int i = 0; i < SOURCES; i++) {
		struct source *s = &c->sources[i];
		if (s->id == p->id) return s->used = ++c->count, s;
		if (s->used < place->used) place = s;
	}
	if (!one_buffer(p)) return no(why, "the desktop's picture lies in separate buffers"), NULL;
	/* Unused for at least as many pictures as there are places, so its copy is long done. */
	drop_image(c, &place->image);
	place->id = 0;
	VkSubresourceLayout planes[PLANES] = { 0 };
	for (uint32_t i = 0; i < p->planes; i++) {
		planes[i].offset = p->offsets[i];
		planes[i].rowPitch = p->strides[i];
	}
	const VkImageDrmFormatModifierExplicitCreateInfoEXT layout = { .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT,
		.drmFormatModifier = p->modifier, .drmFormatModifierPlaneCount = p->planes, .pPlaneLayouts = planes };
	if (!make_image(c, &place->image, &layout, VK_IMAGE_USAGE_TRANSFER_SRC_BIT, p->fds[0])) {
		drop_image(c, &place->image);
		return NULL;
	}
	place->id = p->id;
	place->used = ++c->count;
	return place;
}

static bool record(struct rl_copy *c, struct slot *s, VkImage from)
{
	const VkImageSubresourceRange all = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 };
	const VkImageSubresourceLayers colour = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 };
	VkImageMemoryBarrier before[2] = { {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT, .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
		.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, .srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT, .dstQueueFamilyIndex = c->family,
		.image = from, .subresourceRange = all }, {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = s->image.image, .subresourceRange = all } };
	VkImageMemoryBarrier after[2] = { before[0], before[1] };
	after[0].srcAccessMask = 0;
	after[0].dstAccessMask = 0;
	after[0].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
	after[1].srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
	after[1].dstAccessMask = 0;
	after[1].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
	for (int i = 0; i < 2; i++) {
		after[i].newLayout = VK_IMAGE_LAYOUT_GENERAL;
		after[i].srcQueueFamilyIndex = c->family;
		after[i].dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
	}
	if (c->BeginCommandBuffer(s->commands, &(VkCommandBufferBeginInfo){ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT }) != VK_SUCCESS) return false;
	c->CmdPipelineBarrier(s->commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 2, before);
	c->CmdCopyImage(s->commands, from, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, s->image.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1,
		&(VkImageCopy){ .srcSubresource = colour, .dstSubresource = colour, .extent = { c->width, c->height, 1 } });
	c->CmdPipelineBarrier(s->commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 2, after);
	return c->EndCommandBuffer(s->commands) == VK_SUCCESS;
}

static struct slot *free_slot(struct rl_copy *c, bool *failed)
{
	for (int i = 0; i < COPIES; i++) {
		struct slot *s = &c->slots[i];
		if (atomic_load(&s->busy)) continue;
		if (!s->fence && !open_slot(c, s)) return *failed = true, NULL;
		const VkResult done = s->submitted ? c->WaitForFences(c->device, 1, &s->fence, VK_TRUE, 0) : VK_SUCCESS;
		/* Dropped before the GPU came to it. */
		if (done == VK_TIMEOUT) continue;
		if (done != VK_SUCCESS || (s->submitted && c->ResetFences(c->device, 1, &s->fence) != VK_SUCCESS)) return *failed = true, NULL;
		s->submitted = false;
		return s;
	}
	return NULL;
}

/* Takes `drawn`, the fence of the compositor's drawing. 1: `out` is the copy, and `*copied` its fence,
 * or -1 when it is done. 0: every copy is in use. -1: `why`, and `p` is not read any more. */
int rl_copy_run(struct rl_copy *c, const struct rl_cast_picture *p, int drawn, struct rl_cast_picture *out, int *copied, const char **why)
{
	const VkPipelineStageFlags stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
	bool failed = false;
	*why = "the graphics driver could not copy a picture";
	*copied = -1;
	struct slot *s = free_slot(c, &failed);
	struct source *from = s ? find_source(c, p, why) : NULL;
	if (!from || !record(c, s, from->image.image)) {
		close(drawn);
		return s || failed ? -1 : 0;
	}
	/* Vulkan keeps the descriptor when it takes it. */
	if (c->ImportSemaphoreFdKHR(c->device, &(VkImportSemaphoreFdInfoKHR){ .sType = VK_STRUCTURE_TYPE_IMPORT_SEMAPHORE_FD_INFO_KHR, .semaphore = s->wait,
		.flags = VK_SEMAPHORE_IMPORT_TEMPORARY_BIT, .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT, .fd = drawn }) != VK_SUCCESS) {
		close(drawn);
		return -1;
	}
	if (c->QueueSubmit(c->queue, 1, &(VkSubmitInfo){ .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = 1, .pWaitSemaphores = &s->wait,
		.pWaitDstStageMask = &stage, .commandBufferCount = 1, .pCommandBuffers = &s->commands, .signalSemaphoreCount = 1, .pSignalSemaphores = &s->done },
		s->fence) != VK_SUCCESS) return -1;
	s->submitted = true;
	/* Readers find the copy's fence in its buffer, as they do in a compositor's. */
	if (c->GetSemaphoreFdKHR(c->device, &(VkSemaphoreGetFdInfoKHR){ .sType = VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR,
		.semaphore = s->done, .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT }, copied) != VK_SUCCESS ||
	    (*copied >= 0 && ioctl(s->fd, DMA_BUF_IOCTL_IMPORT_SYNC_FILE, &(struct dma_buf_import_sync_file){ .flags = DMA_BUF_SYNC_WRITE, .fd = *copied }))) {
		(void)c->WaitForFences(c->device, 1, &s->fence, VK_TRUE, PATIENCE_NS);
		if (*copied >= 0) close(*copied);
		*why = "the copy's fence cannot be shared";
		return -1;
	}
	*out = *p;
	for (uint32_t i = 0; i < p->planes; i++) {
		out->fds[i] = s->fd;
		out->offsets[i] = s->offsets[i];
		out->strides[i] = s->strides[i];
	}
	out->buffer = NULL;
	out->memory = NULL;
	out->copy = s;
	atomic_store(&s->busy, true);
	return 1;
}
void rl_copy_free(const struct rl_cast_picture *p) { if (p->copy) atomic_store(&p->copy->busy, false); }

bool rl_copy_fits(const struct rl_copy *c, const struct rl_cast_picture *p)
{
	return c->width == p->width && c->height == p->height && c->fourcc == p->fourcc && c->modifier == p->modifier && c->planes == p->planes;
}

void rl_copy_close(struct rl_copy *c)
{
	if (!c) return;
	if (c->device && c->DestroyDevice) {
		bool idle = true;
		for (int i = 0; i < COPIES; i++) {
			const VkResult done = c->slots[i].submitted ? c->WaitForFences(c->device, 1, &c->slots[i].fence, VK_TRUE, PATIENCE_NS) : VK_SUCCESS;
			/* A lost device works on nothing any more. */
			idle &= done == VK_SUCCESS || done == VK_ERROR_DEVICE_LOST;
		}
		/* A GPU that hangs still uses all of it. */
		if (!idle) return;
		for (int i = 0; i < COPIES; i++) {
			struct slot *s = &c->slots[i];
			drop_image(c, &s->image);
			if (s->fd > 0) close(s->fd);
			if (s->wait) c->DestroySemaphore(c->device, s->wait, NULL);
			if (s->done) c->DestroySemaphore(c->device, s->done, NULL);
			if (s->fence) c->DestroyFence(c->device, s->fence, NULL);
		}
		for (int i = 0; i < SOURCES; i++) drop_image(c, &c->sources[i].image);
		if (c->pool) c->DestroyCommandPool(c->device, c->pool, NULL);
		c->DestroyDevice(c->device, NULL);
	}
	if (c->instance && c->DestroyInstance) c->DestroyInstance(c->instance, NULL);
	if (c->library) dlclose(c->library);
	free(c);
}
/* For pictures like `p`, on the GPU `node` is open on. */
struct rl_copy *rl_copy_open(int node, const struct rl_cast_picture *p, const char **why)
{
	struct rl_copy *c = calloc(1, sizeof(*c));
	*why = "no memory";
	if (!c) return NULL;
	c->width = p->width;
	c->height = p->height;
	c->fourcc = p->fourcc;
	c->modifier = p->modifier;
	c->planes = p->planes;
	if (format(p->fourcc) == VK_FORMAT_UNDEFINED) *why = "the picture's format is not one this copies";
	else if (open_device(c, node, why) && can_copy(c, why)) {
		/* The first copies must not wait for this. */
		*why = "the graphics driver makes no such picture";
		if (open_slot(c, &c->slots[0]) && open_slot(c, &c->slots[1]) && open_slot(c, &c->slots[2])) return c;
	}
	rl_copy_close(c);
	return NULL;
}
