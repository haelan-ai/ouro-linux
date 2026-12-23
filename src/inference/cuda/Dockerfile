# SPDX-License-Identifier: MPL-2.0

# The CUDA extension: NVIDIA's CUDA driver library, built for the kernel
# driver set the board's image carries (DRIVER, its board file's
# modules=), what it needs, the glibc they run on, our transformer kernels
# (kernels.ptx) compiled for that GPU, and the GPU helper that runs them
# (src/inference/cuda/gpu), laid out as the extension's root, packed read-only
# as EROFS with a dm-verity hash tree. Only this image holds glibc: nothing
# in the OS links it.
#
# DRIVER=nvgpu, the default: the Jetson Orin's, from Jetson Linux r39.2.2
# (the nvgpu build, which matches the kernel's driver), with the Tegra
# libraries it needs. DRIVER=nvidia: NVIDIA's open GPU modules', such as
# the DGX Spark's GB10, the same release as the kernel's modules
# (580.196.07), with the GPU's own firmware, GSP, which the driver loads
# when the GPU is first opened, too large for the boot image: the board's
# command line points the kernel's firmware loader here
# (firmware_class.path).
#
# libcuda opens libnvcucompat.so by name as cuInit starts, and fails
# without it (CUDA_ERROR_UNKNOWN): it's in nvidia-l4t-cuda.
#
# Inputs are pinned: the base image by digest, and each of NVIDIA's
# packages by its SHA-256; with no timestamps, a fixed UUID and no salt,
# the same inputs give the same image and the same root hash.
#
# `cargo xtask extension cuda` builds it in three steps: the `libraries`
# stage, NVIDIA's libraries alone, which the helper links against; the
# helper, for glibc, in the official Rust image; then the image, with the
# helper given as the build context `programs`.

# The driver set it's built for, as the board's image carries it.
ARG DRIVER=nvgpu

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS tools
RUN apt-get update \
 && apt-get install -y --no-install-recommends erofs-utils cryptsetup-bin \
 && rm -rf /var/lib/apt/lists/*

FROM tools AS packages-nvgpu
ARG REPO=https://repo.download.nvidia.com/jetson/som/pool/main/n
ARG RELEASE=39.2.2-20261112230500
ADD --checksum=sha256:b7f8538410e7b5845e7d17062cd2b59fc76737f86c008b0c4d305d932598ec6f \
    ${REPO}/nvidia-l4t-cuda-nvgpu/nvidia-l4t-cuda-nvgpu_${RELEASE}_arm64.deb /packages/cuda-nvgpu.deb
ADD --checksum=sha256:d10d5e95a4970e7667c08fd987e4d37ac6efa1268b6ee07ecf769a537bfa43c3 \
    ${REPO}/nvidia-l4t-core/nvidia-l4t-core_${RELEASE}_arm64.deb /packages/core.deb
ADD --checksum=sha256:caf27c435cf6eb14977e707281b71e3b60e694024a4aee070fb974c955106182 \
    ${REPO}/nvidia-l4t-cuda/nvidia-l4t-cuda_${RELEASE}_arm64.deb /packages/cuda.deb
RUN for p in /packages/*.deb; do dpkg-deb -x "$p" /unpacked; done

# NVIDIA's packages for its open GPU modules, from its CUDA repository
# for Ubuntu 24.04 on arm64 servers (sbsa): libcuda, which opens the JIT
# and its compiler library by name when a program hands it PTX, and the
# GPU's firmware.
FROM tools AS packages-nvidia
ARG REPO=https://developer.download.nvidia.com/compute/cuda/repos/ubuntu2404/sbsa
ARG RELEASE=580.196.07-1ubuntu1
ADD --checksum=sha256:107fb7a55642a015aa53c517f913d287b80fd7f647ffc4a53bdb6a164da3aa2e \
    ${REPO}/libnvidia-compute-580_${RELEASE}_arm64.deb /packages/compute.deb
ADD --checksum=sha256:7bba438df8fea4f8ed7e3876e279cbd20a7784f7cb504b92aa086510c336bfde \
    ${REPO}/libnvidia-gpucomp-580_${RELEASE}_arm64.deb /packages/gpucomp.deb
ADD --checksum=sha256:6deaa4fdd4d1403ba3edfda1d57182cfed75a6ff574505e25fb3bc8aa4dfafd0 \
    ${REPO}/nvidia-firmware-580_${RELEASE}_arm64.deb /packages/firmware.deb
RUN for p in /packages/*.deb; do dpkg-deb -x "$p" /unpacked; done

# What the helper links against: libcuda, and the libraries it needs.
FROM scratch AS libraries-nvgpu
COPY --from=packages-nvgpu /unpacked/opt/nvidia/l4t-gpu-libs/nvgpu/libcuda.so.1.1 /libcuda.so
COPY --from=packages-nvgpu /unpacked/usr/lib/aarch64-linux-gnu/nvidia/ /

FROM scratch AS libraries-nvidia
COPY --from=packages-nvidia /unpacked/usr/lib/aarch64-linux-gnu/libcuda.so.580.196.07 /libcuda.so

FROM libraries-${DRIVER} AS libraries

# Our kernels, compiled to Orin's machine code (sm_87) by the ptxas of the
# CUDA release the driver was built with, 13.1, so the node needs no PTX
# compiler.
FROM tools AS kernels-nvgpu
ADD --checksum=sha256:492c80af4cef4a0f8a4055a8d6c11e2751d929403cfd332c4c608cd521d6c334 \
    https://developer.download.nvidia.com/compute/cuda/repos/ubuntu2404/sbsa/cuda-nvcc-13-1_13.1.80-1_arm64.deb /nvcc.deb
COPY kernels.ptx /kernels.ptx
RUN dpkg-deb -x /nvcc.deb /nvcc \
 && /nvcc/usr/local/cuda-13.1/bin/ptxas -arch=sm_87 /kernels.ptx -o /kernels.cubin

# And to GB10's (sm_121) by the ptxas of the CUDA release driver 580 is,
# 13.0: a cubin from a newer one may not load on it.
FROM tools AS kernels-nvidia
ADD --checksum=sha256:9b61d13de85452e0575960d12256ac4d5eee4233a4b79fe390fcd844f919a595 \
    https://developer.download.nvidia.com/compute/cuda/repos/ubuntu2404/sbsa/cuda-nvcc-13-0_13.0.88-1_arm64.deb /nvcc.deb
COPY kernels.ptx /kernels.ptx
RUN dpkg-deb -x /nvcc.deb /nvcc \
 && /nvcc/usr/local/cuda-13.0/bin/ptxas -arch=sm_121 /kernels.ptx -o /kernels.cubin

FROM kernels-${DRIVER} AS kernels

# NVIDIA's libraries in /root/lib/nvidia, where the GPU helper finds them,
# and anything else of the driver's the extension carries.
FROM tools AS drivers-nvgpu
COPY --from=packages-nvgpu /unpacked/opt/nvidia/l4t-gpu-libs/nvgpu/libcuda.so.1.1 /root/lib/nvidia/libcuda.so.1
RUN mkdir -p /root/lib/nvidia
COPY --from=packages-nvgpu \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvcucompat.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvos.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_chip.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_gpu.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_host1x.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_mem.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_surface.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvrm_sync.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvsciipc.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvsocsys.so \
    /unpacked/usr/lib/aarch64-linux-gnu/nvidia/libnvtegrahv.so \
    /root/lib/nvidia/

# libcuda, the JIT and its compiler library, by the names libcuda opens
# them; and GSP's firmware for Ampere and later GPUs, GB10 among them, at
# firmware/nvidia/<release>/, where the driver asks for it, with NVIDIA's
# license for it.
FROM tools AS drivers-nvidia
RUN mkdir -p /root/lib/nvidia /root/firmware/nvidia/580.196.07
COPY --from=packages-nvidia /unpacked/usr/lib/aarch64-linux-gnu/libcuda.so.580.196.07 /root/lib/nvidia/libcuda.so.1
COPY --from=packages-nvidia /unpacked/usr/lib/aarch64-linux-gnu/libnvidia-ptxjitcompiler.so.580.196.07 /root/lib/nvidia/libnvidia-ptxjitcompiler.so.1
COPY --from=packages-nvidia /unpacked/usr/lib/aarch64-linux-gnu/libnvidia-gpucomp.so.580.196.07 /root/lib/nvidia/libnvidia-gpucomp.so.580.196.07
COPY --from=packages-nvidia /unpacked/lib/firmware/nvidia/580.196.07/gsp_ga10x.bin /root/firmware/nvidia/580.196.07/gsp_ga10x.bin
COPY --from=packages-nvidia /unpacked/usr/share/doc/nvidia-firmware-580/copyright /root/firmware/nvidia/580.196.07/LICENSE

# The extension's root: glibc and its loader in /lib, with GCC's unwinder
# (libgcc_s), which Rust's std on glibc links; NVIDIA's libraries in
# /lib/nvidia, where the GPU helper finds them; the helper in /bin. It is
# built in /root, which Debian keeps 0700: opened to 0755, as the root of
# the mounted extension, so programs other than root can reach it.
FROM drivers-${DRIVER} AS image
COPY --from=kernels /kernels.cubin /root/share/kernels.cubin
COPY --from=programs gpu /root/bin/gpu
# What it brings: the GPU helper, run through the extension's own loader
# and libraries, its declaration (gpu/declaration.yaml, the one source, as
# plugins/gpu.yaml). Only the copy in the signed image says who it runs as,
# and whether it runs at all: init reads this folder only for the names in
# it, and says any the image doesn't declare.
COPY gpu/declaration.yaml /root/plugins/gpu.yaml
RUN cd /usr/lib/aarch64-linux-gnu \
 && cp ld-linux-aarch64.so.1 libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 \
      libgcc_s.so.1 /root/lib/ \
 && chmod 755 /root \
 && mkdir -p /out \
 && mkfs.erofs -T 0 --all-root -U 00000000-0000-0000-0000-000000000000 /out/cuda.erofs /root \
 && veritysetup format --salt=- --uuid=00000000-0000-0000-0000-000000000000 \
      /out/cuda.erofs /out/cuda.verity | sed -n 's/^Root hash:[[:space:]]*//p' > /out/cuda.roothash \
 && test -s /out/cuda.roothash \
 && (cd /root && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum) > /out/cuda.files

FROM scratch
COPY --from=image /out/ /
