# SPDX-License-Identifier: MPL-2.0
"""Host adapter for the pinned ARM64 libllama ABI. stdout is binary."""
import ctypes as c
import math
import struct
import sys


def trace(output, prompt, width, steps, decode):
    """OFR1. Each prediction consumes the preceding reference winner."""
    def words(*values):
        output.write(struct.pack("<%dI" % len(values), *values))

    output.write(b"OFR1")
    words(width, len(prompt), *prompt, steps)
    for token in prompt[:-1]:
        decode(token, False)
    token = prompt[-1]
    for _ in range(steps):
        layers, scores = decode(token, True)
        if not layers or len(scores) != width or not all(map(math.isfinite, scores)):
            raise ValueError("missing residuals or invalid logits")
        words(token, len(layers))
        for index, layer in enumerate(layers):
            words(index, len(layer) // 4)
            output.write(layer)
        token = max(range(width), key=scores.__getitem__)
        words(token)
        output.write(struct.pack("<%df" % width, *scores))


# Only for the image digest in mod.rs. Unused fields with the same layout
# are grouped. Review the layouts against include/llama.h on any update.
P, I, F, B, S = c.c_void_p, c.c_int32, c.c_float, c.c_bool, c.c_char_p
Callback = c.CFUNCTYPE(B, P, B, P)


class Weights(c.Structure):
    _fields_ = [
        ("devices", P * 2), ("layers", I), ("modes", I * 4), ("hooks", P * 4),
        ("vocab", B), ("check", B), ("repack", B), ("flags", B * 3),
    ]


class Params(c.Structure):
    _fields_ = [
        ("ctx", I), ("batch", I), ("micro", I), ("shape", I * 4),
        ("threads", I), ("threads_batch", I), ("modes", I * 4), ("flash", I),
        ("rope", F * 6), ("orig", I), ("eval", Callback), ("user", P),
        ("k", I), ("v", I), ("moe", c.c_size_t), ("share", F),
        ("hooks", P * 3), ("flags", B * 6), ("more", P * 3),
    ]


class Batch(c.Structure):
    _fields_ = [("n", I), ("ptrs", P * 6)]


def residual_index(title, prefix):
    # Views inherit the source name, e.g. "l_last-0 (reshaped)".
    # Only the original numbered output is a block residual.
    if not title.startswith(prefix):
        return None
    suffix = title[len(prefix):]
    if not suffix.isdigit() or (len(suffix) > 1 and suffix.startswith(b"0")):
        return None
    return int(suffix)


def run(path, architecture, prompt, steps):
    if sys.byteorder != "little" or c.sizeof(P) != 8:
        raise RuntimeError("expected little-endian 64-bit reference")
    lib = c.CDLL("/app/libllama.so", mode=c.RTLD_GLOBAL)

    def fn(name, result, *args):
        f = getattr(lib, name)
        f.restype = result
        f.argtypes = args
        return f

    name = fn("ggml_get_name", S, P)
    size = fn("ggml_nbytes", c.c_size_t, P)
    flat = fn("ggml_is_contiguous", B, P)
    read = fn("ggml_backend_tensor_get", None, P, P, c.c_size_t, c.c_size_t)
    prefix = b"l_last-" if architecture == "qwen4exp" else b"l_out-"
    layers, errors = [], []
    capture = False

    @Callback
    def watch(tensor, ask, user):
        # ctypes cannot propagate exceptions out of a C callback.
        try:
            layer = residual_index(name(tensor), prefix) if capture else None
            if layer is None:
                return not ask
            if ask:
                return True
            length = size(tensor)
            if I.from_address(tensor).value != 0 or not flat(tensor) or length % 4:
                raise ValueError("expected contiguous F32 residual")
            if not length or layer != len(layers):
                raise ValueError("unexpected residual size or layer order")
            data = (c.c_char * length)()
            read(tensor, data, 0, length)
            layers.append(bytes(data))
            return True
        except Exception as error:
            errors.append(str(error))
            return False

    fn("ggml_backend_load_all_from_path", None, S)(b"/app")
    fn("llama_backend_init", None)()
    weights = fn("llama_model_default_params", Weights)()
    weights.layers = 0
    weights.repack = False
    model = fn("llama_model_load_from_file", P, S, Weights)(path.encode(), weights)
    if not model:
        raise RuntimeError("reference model load failed")
    cfg = fn("llama_context_default_params", Params)()
    cfg.ctx = 2048
    cfg.batch = cfg.micro = 1
    cfg.threads = cfg.threads_batch = 1
    cfg.k = cfg.v = 0 if architecture == "nemochonk" else 1  # F32 or F16
    cfg.flash = 0
    cfg.eval = watch
    context = fn("llama_init_from_model", P, P, Params)(model, cfg)
    if not context:
        raise RuntimeError("reference context creation failed")
    vocab = fn("llama_model_get_vocab", P, P)(model)
    width = fn("llama_vocab_n_tokens", I, P)(vocab)
    tokenize = fn("llama_tokenize", I, P, S, I, P, I, B, B)
    ids = (I * cfg.ctx)()
    text = prompt.encode()
    count = tokenize(vocab, text, len(text), ids, cfg.ctx, True, False)
    if not 0 < count <= cfg.ctx - steps + 1:
        raise ValueError("invalid prompt length")
    batch = fn("llama_batch_get_one", Batch, P, I)
    advance = fn("llama_decode", I, P, Batch)
    sync = fn("llama_synchronize", None, P)
    scores = fn("llama_get_logits_ith", c.POINTER(F), P, I)

    def decode(token, predict):
        nonlocal capture
        capture = predict
        layers.clear()
        value = I(token)
        if advance(context, batch(c.byref(value), 1)) != 0:
            raise RuntimeError("reference decode failed")
        sync(context)
        if errors:
            raise RuntimeError(errors[0])
        if predict:
            logits = scores(context, -1)
            if not logits:
                raise RuntimeError("missing logits")
            return layers, logits[:width]

    trace(sys.stdout.buffer, ids[:count], width, steps, decode)
    fn("llama_free", None, P)(context)
    fn("llama_model_free", None, P)(model)


if __name__ == "__main__":
    run(*sys.argv[1:4], int(sys.argv[4]))
