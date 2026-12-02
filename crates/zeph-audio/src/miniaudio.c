#include <stddef.h>

static void* zeph_malloc(size_t size);
static void* zeph_realloc(void* pointer, size_t size);

#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MA_NO_FLAC
#define MA_NO_MP3
#define MA_MALLOC(size) zeph_malloc(size)
#define MA_REALLOC(pointer, size) zeph_realloc(pointer, size)
#define MA_DR_WAV_MALLOC(size) zeph_malloc(size)
#define MA_DR_WAV_REALLOC(pointer, size) zeph_realloc(pointer, size)
#include "miniaudio.h"

#define ZEPH_AUDIO_CHANNELS 2
#define ZEPH_AUDIO_RATE 48000

typedef enum {
    ZEPH_OFFLINE,
    ZEPH_DEFAULT_DEVICE,
    ZEPH_NULL_DEVICE
} zeph_mode;

typedef struct {
    ma_context context;
    ma_resource_manager resources;
    ma_engine engine;
    MA_ATOMIC(8, ma_uint64) rt_allocations;
    MA_ATOMIC(8, ma_uint64) mixed_frames;
    MA_ATOMIC(8, ma_uint64) device_frames;
    zeph_mode mode;
} zeph_audio;

typedef struct {
    ma_sound sound;
    ma_audio_buffer_ref buffer;
    float* pcm;
} zeph_sound;

#if defined(_MSC_VER)
__declspec(thread) static zeph_audio* mixing_engine;
#else
static _Thread_local zeph_audio* mixing_engine;
#endif

#if defined(MA_USE_WIN32_FILEIO)
static INIT_ONCE file_io_once = INIT_ONCE_STATIC_INIT;

static BOOL CALLBACK zeph_init_file_io(PINIT_ONCE once, PVOID parameter, PVOID* context) {
    (void)once;
    (void)parameter;
    (void)context;
    /* miniaudio's VFS initializes its shared seek procedures lazily, without a lock. */
    ma_win32_fileio_init();
    return ma_SetFilePointer != NULL || ma_SetFilePointerEx != NULL;
}
#endif

static void* zeph_malloc(size_t size) {
    if (mixing_engine != NULL) {
        ma_atomic_fetch_add_64(&mixing_engine->rt_allocations, 1);
    }
    return malloc(size);
}

static void* zeph_realloc(void* pointer, size_t size) {
    if (mixing_engine != NULL) {
        ma_atomic_fetch_add_64(&mixing_engine->rt_allocations, 1);
    }
    return realloc(pointer, size);
}

static void* zeph_allocate(size_t size, void* user) {
    (void)user;
    return zeph_malloc(size);
}

static void* zeph_reallocate(void* pointer, size_t size, void* user) {
    (void)user;
    return zeph_realloc(pointer, size);
}

static void zeph_free(void* pointer, void* user) {
    (void)user;
    free(pointer);
}

static ma_result zeph_read(zeph_audio* audio, float* output, ma_uint32 frames) {
    ma_uint64 written = 0;
    zeph_audio* previous = mixing_engine;
    mixing_engine = audio;
    ma_result result = ma_engine_read_pcm_frames(&audio->engine, output, frames, &written);
    mixing_engine = previous;
    if (written < frames) {
        memset(output + written * ZEPH_AUDIO_CHANNELS, 0,
               (frames - written) * ZEPH_AUDIO_CHANNELS * sizeof(float));
    }
    ma_atomic_fetch_add_64(&audio->mixed_frames, written);
    return result;
}

static void zeph_device_callback(ma_device* device, void* output, const void* input,
                                 ma_uint32 frames) {
    ma_engine* engine = device->pUserData;
    zeph_audio* audio = engine->allocationCallbacks.pUserData;
    (void)input;
    zeph_read(audio, output, frames);
    ma_atomic_fetch_add_64(&audio->device_frames, frames);
}

int zeph_audio_create(int mode, zeph_audio** output) {
#if defined(MA_USE_WIN32_FILEIO)
    if (!InitOnceExecuteOnce(&file_io_once, zeph_init_file_io, NULL, NULL)) {
        return MA_UNAVAILABLE;
    }
#endif
    const ma_backend real_backends[] = {
        ma_backend_wasapi, ma_backend_dsound, ma_backend_winmm, ma_backend_coreaudio,
        ma_backend_pulseaudio, ma_backend_alsa, ma_backend_jack
    };
    const ma_backend null_backend = ma_backend_null;
    zeph_audio* audio = calloc(1, sizeof(*audio));
    if (audio == NULL) {
        return MA_OUT_OF_MEMORY;
    }
    audio->mode = (zeph_mode)mode;
    const ma_allocation_callbacks callbacks = { audio, zeph_allocate, zeph_reallocate, zeph_free };
    ma_result result;
    if (mode != ZEPH_OFFLINE) {
        ma_context_config context = ma_context_config_init();
        context.allocationCallbacks = callbacks;
        const ma_backend* backends = mode == ZEPH_NULL_DEVICE ? &null_backend : real_backends;
        ma_uint32 count = mode == ZEPH_NULL_DEVICE ? 1 : sizeof(real_backends) / sizeof(*real_backends);
        result = ma_context_init(backends, count, &context, &audio->context);
        if (result != MA_SUCCESS) {
            free(audio);
            return result;
        }
    }

    ma_resource_manager_config resources = ma_resource_manager_config_init();
    resources.allocationCallbacks = callbacks;
    resources.decodedFormat = ma_format_f32;
    resources.decodedSampleRate = ZEPH_AUDIO_RATE;
    if (mode == ZEPH_OFFLINE) {
        resources.flags = MA_RESOURCE_MANAGER_FLAG_NO_THREADING;
        resources.jobThreadCount = 0;
    }
    result = ma_resource_manager_init(&resources, &audio->resources);
    if (result != MA_SUCCESS) {
        if (mode != ZEPH_OFFLINE) {
            ma_context_uninit(&audio->context);
        }
        free(audio);
        return result;
    }

    ma_engine_config engine = ma_engine_config_init();
    engine.allocationCallbacks = callbacks;
    engine.pResourceManager = &audio->resources;
    engine.noDevice = mode == ZEPH_OFFLINE;
    engine.noAutoStart = MA_TRUE;
    engine.pContext = engine.noDevice ? NULL : &audio->context;
    engine.dataCallback = zeph_device_callback;
    engine.channels = ZEPH_AUDIO_CHANNELS;
    engine.sampleRate = ZEPH_AUDIO_RATE;
    engine.gainSmoothTimeInFrames = 64;
    result = ma_engine_init(&engine, &audio->engine);
    if (result != MA_SUCCESS) {
        ma_resource_manager_uninit(&audio->resources);
        if (mode != ZEPH_OFFLINE) {
            ma_context_uninit(&audio->context);
        }
        free(audio);
        return result;
    }
    *output = audio;
    return MA_SUCCESS;
}

void zeph_audio_destroy(zeph_audio* audio) {
    ma_engine_uninit(&audio->engine);
    ma_resource_manager_uninit(&audio->resources);
    if (audio->mode != ZEPH_OFFLINE) {
        ma_context_uninit(&audio->context);
    }
    free(audio);
}

const char* zeph_audio_backend(zeph_audio* audio) {
    return audio->mode == ZEPH_OFFLINE ? "offline" : ma_get_backend_name(audio->context.backend);
}

int zeph_audio_start(zeph_audio* audio) {
    return audio->mode == ZEPH_OFFLINE ? MA_SUCCESS : ma_engine_start(&audio->engine);
}

int zeph_audio_stop(zeph_audio* audio) {
    return audio->mode == ZEPH_OFFLINE ? MA_SUCCESS : ma_engine_stop(&audio->engine);
}

int zeph_audio_mix(zeph_audio* audio, float* output, ma_uint32 frames) {
    while (frames > 0) {
        ma_result result;
        do {
            result = ma_resource_manager_process_next_job(&audio->resources);
        } while (result == MA_SUCCESS);
        if (result != MA_NO_DATA_AVAILABLE) {
            return result;
        }
        /* Offline callers can run faster than decoding. Service streaming jobs between mix blocks. */
        ma_uint32 count = frames < 256 ? frames : 256;
        result = zeph_read(audio, output, count);
        if (result != MA_SUCCESS) {
            return result;
        }
        output += count * ZEPH_AUDIO_CHANNELS;
        frames -= count;
    }
    return MA_SUCCESS;
}

ma_uint64 zeph_audio_rt_allocations(zeph_audio* audio) {
    return ma_atomic_load_64(&audio->rt_allocations);
}

ma_uint64 zeph_audio_mixed_frames(zeph_audio* audio) {
    return ma_atomic_load_64(&audio->mixed_frames);
}

ma_uint64 zeph_audio_device_frames(zeph_audio* audio) {
    return ma_atomic_load_64(&audio->device_frames);
}

void zeph_audio_position(ma_sound* sound, const float* position, float gain) {
    ma_sound_set_position(sound, position[0], position[1], position[2]);
    ma_sound_set_volume(sound, gain);
}

#if defined(_WIN32)
typedef wchar_t zeph_path_char;
#define zeph_init_stream ma_sound_init_from_file_w
#else
typedef char zeph_path_char;
#define zeph_init_stream ma_sound_init_from_file
#endif

int zeph_audio_stream(zeph_audio* audio, const zeph_path_char* path, int looping,
                      const float* position, float gain, ma_sound** output) {
    zeph_sound* sound = calloc(1, sizeof(*sound));
    if (sound == NULL) {
        return MA_OUT_OF_MEMORY;
    }
    ma_uint32 flags = MA_SOUND_FLAG_STREAM | (looping ? MA_SOUND_FLAG_LOOPING : 0);
    ma_result result = zeph_init_stream(&audio->engine, path, flags, NULL, NULL, &sound->sound);
    if (result != MA_SUCCESS) {
        free(sound);
        return result;
    }
    zeph_audio_position(&sound->sound, position, gain);
    *output = &sound->sound;
    return MA_SUCCESS;
}

static ma_result zeph_decode_cue(zeph_sound* sound, const void* bytes, size_t size) {
    const ma_decoder_config config = ma_decoder_config_init(
        ma_format_f32, ZEPH_AUDIO_CHANNELS, ZEPH_AUDIO_RATE);
    ma_decoder decoder;
    ma_result result = ma_decoder_init_memory(bytes, size, &config, &decoder);
    if (result != MA_SUCCESS) {
        return result;
    }
    ma_uint64 frames = 0;
    result = ma_decoder_get_length_in_pcm_frames(&decoder, &frames);
    if (result == MA_SUCCESS && (frames == 0 || frames > 2 * ZEPH_AUDIO_RATE)) {
        result = MA_OUT_OF_RANGE;
    }
    if (result == MA_SUCCESS) {
        sound->pcm = malloc((size_t)frames * ZEPH_AUDIO_CHANNELS * sizeof(float));
        if (sound->pcm == NULL) {
            result = MA_OUT_OF_MEMORY;
        }
    }
    if (result == MA_SUCCESS) {
        ma_uint64 read = 0;
        result = ma_decoder_read_pcm_frames(&decoder, sound->pcm, frames, &read);
        if (read == frames && (result == MA_SUCCESS || result == MA_AT_END)) {
            result = ma_audio_buffer_ref_init(
                ma_format_f32, ZEPH_AUDIO_CHANNELS, sound->pcm, frames, &sound->buffer);
            sound->buffer.sampleRate = ZEPH_AUDIO_RATE;
        } else if (result == MA_SUCCESS) {
            result = MA_INVALID_DATA;
        }
    }
    ma_decoder_uninit(&decoder);
    return result;
}

int zeph_audio_cue(zeph_audio* audio, const void* bytes, size_t size, float gain,
                   ma_sound** output) {
    zeph_sound* sound = calloc(1, sizeof(*sound));
    if (sound == NULL) {
        return MA_OUT_OF_MEMORY;
    }
    ma_result result = zeph_decode_cue(sound, bytes, size);
    if (result == MA_SUCCESS) {
        result = ma_sound_init_from_data_source(
            &audio->engine, &sound->buffer, MA_SOUND_FLAG_NO_SPATIALIZATION, NULL, &sound->sound);
    }
    if (result != MA_SUCCESS) {
        free(sound->pcm);
        free(sound);
        return result;
    }
    ma_sound_set_volume(&sound->sound, gain);
    *output = &sound->sound;
    return MA_SUCCESS;
}

void zeph_audio_remove(ma_sound* sound) {
    ma_sound_uninit(sound);
    free(((zeph_sound*)sound)->pcm);
    free(sound);
}

int zeph_audio_play(ma_sound* sound) {
    return ma_sound_start(sound);
}

int zeph_audio_pause(ma_sound* sound) {
    return ma_sound_stop(sound);
}

int zeph_audio_cue_finished(ma_sound* sound) {
    return ma_sound_at_end(sound);
}

void zeph_audio_gain(ma_sound* sound, float gain) {
    ma_sound_set_volume(sound, gain);
}
