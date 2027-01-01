/* A picture as `Raw` in stream.rs has it. */
#ifndef RL_PICTURE_H
#define RL_PICTURE_H
#include <stdint.h>
#define PLANES 4
struct pw_buffer;
struct memory;
struct slot;
struct rl_cast_picture {
	uint32_t width, height, fourcc, dmabuf, planes, bytes_length;
	int32_t fds[PLANES];
	uint32_t offsets[PLANES], strides[PLANES];
	uint64_t modifier, id, presented_ns;
	const uint8_t *bytes;
	/* The compositor's buffer, or else this host's copy. */
	struct pw_buffer *buffer;
	struct memory *memory;
	struct slot *copy;
};
#endif
