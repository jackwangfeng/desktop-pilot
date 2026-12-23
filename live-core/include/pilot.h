#pragma once
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
#ifdef __APPLE__
typedef struct { uint32_t id, vendor, model, serial, primary; } DPMacOutput;
/* Static UTF-8 name. The replacement index is -1 when sharing must pause.
 * The outputs array is borrowed only during this call. */
const char *dp_mac_output_kind(DPMacOutput output);
int32_t dp_mac_output_replacement(DPMacOutput original, const DPMacOutput *outputs,
                                  size_t count, uint32_t single_at_start);
#endif
/* A handle belongs to one serial client. No concurrent calls or reentry.
 * Callback strings remain caller-owned until dp_process returns. */
typedef const char *(*dp_video_cb)(void *context, uint32_t codec, uint32_t first);
void *dp_new(int32_t writable);
void dp_free(void *core);
void dp_reset(void *core);
void dp_release(char *response);
/* Direct sharing, read-only unless the host enables control. Release addresses (JSON array) and URI
 * strings with dp_release. Pass borrowed UTF-8 C strings to start. All calls
 * on the handle are serial. Stop once, before closing the local endpoint. */
char *dp_direct_addresses(void);
void *dp_direct_start(const char *endpoint, const char *bind_address);
void *dp_direct_start_configured(const char *endpoint, const char *bind_address);
/* Desktop discovery requires separate explicit consent and a multi-window endpoint. */
void *dp_direct_start_ai_desktop(const char *endpoint, const char *bind_address, int32_t writable);
void *dp_direct_start_ai(const char *endpoint, const char *bind_address, int32_t writable);
int32_t dp_direct_active(void *handle);
char *dp_direct_uri(void *handle);
/* Issue a single-use password. Zero disables relay. UINT32_MAX only reads status. Release JSON using dp_release. */
char *dp_direct_access(void *handle, uint32_t id);
int32_t dp_direct_relay_status(void *handle);
/* PCM16LE mono 24000 Hz. Zero bytes enables, NULL with length 1 disables. */
void dp_direct_audio(void *handle, const uint8_t *pcm, uintptr_t length);
/* Register once for this invitation. Worker invokes the callbacks with the original generation.
 * Read returns a malloc-owned UTF-8 string or NULL. Write returns 1 on success. */
/* Callback borrows JSON synchronously. NULL releases held input for this generation. */
void dp_direct_input(void *handle, int32_t (*submit)(uint64_t, uint32_t, uint32_t, const char *));
void dp_direct_clipboard(void *handle, uint64_t generation, char *(*read_text)(uint64_t),
                         int32_t (*write_text)(uint64_t, const char *));
void dp_direct_stop(void *handle);
char *dp_process(void *core, const char *json, const uint8_t *rgb, size_t len,
                 void *context, dp_video_cb video);
#ifdef __cplusplus
}
#endif
