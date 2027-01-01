/* A producer with one buffer, for the tests in cast_tests.rs: cast.c itself with a PipeWire stream
 * that the test plays. The functions under test are the real ones, so these get other names. */
#define rl_cast_is_kwin rl_test_is_kwin
#define rl_cast_close rl_test_cast_close
#define rl_cast_open rl_test_cast_open
#define rl_cast_fd rl_test_cast_fd
#define rl_cast_take rl_test_cast_take
#define rl_cast_acquire rl_test_acquire
#define rl_cast_drops rl_test_drops
#define rl_cast_implicit_fence rl_test_implicit_fence
#define rl_cast_fence rl_test_cast_fence
#define rl_cast_read_until rl_test_read_until
#define rl_cast_release rl_test_cast_release
#include "cast.c"

struct rl_test {
	struct rl_cast cast;
	struct pw_buffer buffer;
	struct spa_buffer pixels;
	struct spa_data datas[3];
	struct spa_chunk chunk;
	struct spa_meta meta;
#ifdef RL_TIMELINE
	struct spa_meta_sync_timeline points;
	uint32_t acquire, release;
#endif
};

void rl_test_close(struct rl_test *t)
{
	remove_buffer(&t->cast, &t->buffer);
#ifdef RL_TIMELINE
	if (t->acquire) drmSyncobjDestroy(t->cast.drm, t->acquire);
	if (t->release) drmSyncobjDestroy(t->cast.drm, t->release);
	for (int i = 1; i < 3; i++) if (t->datas[i].fd > 0) close((int)t->datas[i].fd);
#endif
	close(t->cast.event);
	free(t);
}
/* A buffer around `dmabuf`, with points on two timelines of the GPU `node` unless that is -1. NULL
 * when there are none. */
struct rl_test *rl_test_open(int dmabuf, int node)
{
	struct rl_test *t = calloc(1, sizeof(*t));
	if (!t) return NULL;
	t->cast.event = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	t->cast.drm = node;
	t->cast.dmabuf = true;
	t->cast.format.format = SPA_VIDEO_FORMAT_BGRx;
	t->datas[0] = (struct spa_data){ .type = SPA_DATA_DmaBuf, .fd = dmabuf, .chunk = &t->chunk };
	t->pixels = (struct spa_buffer){ .n_datas = 1, .datas = t->datas };
	t->buffer.buffer = &t->pixels;
	if (node >= 0) {
#ifdef RL_TIMELINE
		int fds[2] = { -1, -1 }, probe = open_timeline(node);
		const bool made = probe >= 0 && !drmSyncobjCreate(node, 0, &t->acquire) && !drmSyncobjCreate(node, 0, &t->release) &&
			!drmSyncobjHandleToFD(node, t->acquire, &fds[0]) && !drmSyncobjHandleToFD(node, t->release, &fds[1]);
		if (probe >= 0) close(probe);
		for (int i = 0; i < 2; i++) t->datas[i + 1] = (struct spa_data){ .type = SPA_DATA_SyncObj, .fd = fds[i] };
		t->meta = (struct spa_meta){ .type = SPA_META_SyncTimeline, .size = sizeof(t->points), .data = &t->points };
		t->pixels = (struct spa_buffer){ .n_metas = 1, .n_datas = 3, .metas = &t->meta, .datas = t->datas };
		if (!made)
#endif
			return rl_test_close(t), NULL;
	}
	add_buffer(&t->cast, &t->buffer);
	return t;
}
/* The producer sends the next picture, already `drawn` or not, and `*out` is what the stream takes. */
bool rl_test_draw(struct rl_test *t, bool drawn, bool unscheduled, struct rl_cast_picture *out)
{
	struct rl_cursor cursor;
	char message[64];
#ifdef RL_TIMELINE
	/* As KWin counts them: the drawing, the release, the next drawing. */
	t->points.acquire_point = t->points.release_point + 1;
	t->points.release_point = t->points.acquire_point + 1;
	t->points.flags = unscheduled ? SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE : 0;
	if (drawn && t->acquire && drmSyncobjTimelineSignal(t->cast.drm, &t->acquire, &t->points.acquire_point, 1)) return false;
#else
	(void)drawn, (void)unscheduled;
#endif
	t->cast.newest = &t->buffer;
	return rl_cast_take(&t->cast, out, &cursor, message, sizeof(message)) == 1;
}
/* The fence that the producer's next drawing into the buffer waits for. Negative when it does not
 * get one, so that it never draws there again. */
int rl_test_released(struct rl_test *t)
{
#ifdef RL_TIMELINE
	if (t->release) return drawn_fence(&(struct timeline){ .drm = t->cast.drm, .acquire = t->release, .point = t->points.release_point });
#endif
	struct dma_buf_export_sync_file out = { .flags = DMA_BUF_SYNC_WRITE, .fd = -1 };
	return ioctl((int)t->datas[0].fd, DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &out) ? -errno : out.fd;
}
/* Whether the producer still reads its release as one that nobody has scheduled. */
bool rl_test_unscheduled(const struct rl_test *t)
{
#ifdef RL_TIMELINE
	return t->points.flags & SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE;
#else
	(void)t;
	return false;
#endif
}
