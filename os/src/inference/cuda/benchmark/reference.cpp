// SPDX-License-Identifier: MPL-2.0
// Private ABI of the benchmark image. Only this file sees llama.h.
#include <llama.h>
#include <cuda_runtime_api.h>
#include <algorithm>
#include <cstdio>
#include <fcntl.h>
#include <memory>
#include <unistd.h>

namespace {
// The file starts at zero for the loader, even on a multi-model device.
// The caller owns the descriptor. No mapping or delayed tensor reads.
struct range {
    int fd;
    off64_t base, length, position;
};

ssize_t read_part(void *p, char *out, size_t n) {
    auto &r = *static_cast<range *>(p);
    n = std::min(n, size_t(r.length - r.position));
    if (!n) return 0;
    const auto got = pread(r.fd, out, n, r.base + r.position);
    if (got > 0) r.position += got;
    return got;
}

int seek_part(void *p, off64_t *offset, int whence) {
    auto &r = *static_cast<range *>(p);
    off64_t from;
    switch (whence) {
    case SEEK_SET: from = 0; break;
    case SEEK_CUR: from = r.position; break;
    case SEEK_END: from = r.length; break;
    default: return -1;
    }
    if (*offset < -from || *offset > r.length - from) return -1;
    *offset = r.position = from + *offset;
    return 0;
}

struct engine {
    range extent{};
    FILE *input = nullptr;
    ggml_backend_dev_t devices[2]{};
    llama_model *model = nullptr;
    llama_context *ctx = nullptr;
    ~engine() {
        if (ctx) llama_free(ctx);
        if (model) llama_model_free(model);
        if (input) fclose(input);
    }
};

// Admission belongs to the Rust caller, which knows whether the device
// shares host RAM. Keep the raw counter visible for comparison.
void report_memory(const char *stage) {
    size_t free, total;
    const auto status = cudaMemGetInfo(&free, &total);
    if (status == cudaSuccess) {
        fprintf(stderr, "gpu: %s: CUDA reports %zu of %zu bytes free\n", stage, free, total);
    } else {
        fprintf(stderr, "gpu: %s: cudaMemGetInfo: %s\n", stage, cudaGetErrorString(status));
    }
}
}

extern "C" void *reference_open(int fd, int64_t base, int64_t bytes, uint32_t context,
                                uint32_t *vocab) noexcept try {
    if (bytes <= 0 || base < 0 || base > INT64_MAX - bytes) return nullptr;
    auto e = std::make_unique<engine>();
    e->extent = {fd, base, bytes, 0};
    cookie_io_functions_t io{read_part, nullptr, seek_part, nullptr};
    e->input = fopencookie(&e->extent, "r", io);
    if (!e->input) return nullptr;
    report_memory("before load");
    static const auto initialized = [] { llama_backend_init(); return true; }();
    (void) initialized;
    e->devices[0] = ggml_backend_dev_by_name("CUDA0");
    if (!e->devices[0]) return nullptr;
    auto model = llama_model_default_params();
    model.devices = e->devices;
    model.n_gpu_layers = INT32_MAX;
    model.split_mode = LLAMA_SPLIT_MODE_NONE;
    model.load_mode = LLAMA_LOAD_MODE_NONE;
    model.lazy_mode = LLAMA_LAZY_MODE_OFF;
    e->model = llama_model_load_from_file_ptr(e->input, model);
    if (!e->model) return nullptr;
    auto cfg = llama_context_default_params();
    cfg.n_ctx = context;
    cfg.n_batch = cfg.n_ubatch = 64;
    cfg.n_seq_max = 1;
    cfg.type_k = cfg.type_v = GGML_TYPE_F32;
    cfg.flash_attn_type = LLAMA_FLASH_ATTN_TYPE_DISABLED;
    cfg.offload_kqv = true;
    e->ctx = llama_init_from_model(e->model, cfg);
    if (!e->ctx || llama_n_ctx_seq(e->ctx) < context) return nullptr;
    report_memory("after load");
    // Both offsets came from the checked, read-only model extent. Never
    // pass length zero (through end of device) or advise a different file.
    const int advice = posix_fadvise(fd, base, bytes, POSIX_FADV_DONTNEED);
    if (advice) fprintf(stderr, "gpu: model cache advice returned %d\n", advice);
    report_memory("after model cache advice");
    *vocab = llama_vocab_n_tokens(llama_model_get_vocab(e->model));
    return e.release();
} catch (...) { return nullptr; }

extern "C" void reference_close(void *p) noexcept { delete static_cast<engine *>(p); }

// The Rust caller owns the history. On a failed partial removal it clears
// the sequence and replays the exact retained prefix.
extern "C" bool reference_trim(void *p, int32_t keep) noexcept try {
    auto mem = llama_get_memory(static_cast<engine *>(p)->ctx);
    if (!mem) return false;
    if (keep) return llama_memory_seq_rm(mem, 0, keep, -1);
    llama_memory_clear(mem, false);
    return true;
} catch (...) { return false; }

extern "C" const float *reference_feed(void *p, const uint32_t *tokens, int32_t count) noexcept try {
    auto ctx = static_cast<engine *>(p)->ctx;
    if (count <= 0 || count > 64) return nullptr;
    llama_token ids[64];
    std::copy_n(tokens, count, ids);
    auto batch = llama_batch_get_one(ids, count);
    if (llama_decode(ctx, batch) != 0) return nullptr;
    llama_synchronize(ctx);
    return llama_get_logits_ith(ctx, -1);
} catch (...) { return nullptr; }
