# SPDX-License-Identifier: MPL-2.0

# Builds a minimal arm64 Linux kernel as a UEFI program with its root inside:
# the kernel's own EFI stub makes `Image` something UEFI firmware can start,
# and the initramfs and command line are built in. One file, then, is the
# whole OS for one version. `cargo xtask` runs this for each image, passing
# the initramfs as the `initramfs` build context and its file name and the
# command line as arguments, and exports the result to target/kernel/<image>.
# A board whose images carry a driver set sets MODULES to its name (its
# board file's modules), and the set's script, <set>.sh, packs it, as
# modules signed with this build's key, with what it needs, into the
# initramfs: nvgpu.sh the Jetson's GPU driver and its firmware, nvidia.sh
# NVIDIA's open GPU modules, the Spark's. The Jetson's image also names its
# device tree, a path in NVIDIA's t23x tree, as DEVICETREE, compiled beside
# the kernel as devicetree.dtb.
#
# Inputs are pinned: the base image by digest, the source tarball by the
# SHA-256 that kernel.org publishes in its signed sha256sums.asc, and
# NVIDIA's sources and firmware by SHA-256, all from one Jetson Linux
# release. patches/ holds our changes to them: linux-*.patch to the
# kernel, the rest to NVIDIA's trees, named for each.

# The compiler and tools. Changes only when the base image or packages do.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS toolchain
RUN apt-get update \
 && apt-get install -y --no-install-recommends bc bison build-essential cpio flex libelf-dev libssl-dev openssl patch xz-utils zstd \
 && rm -rf /var/lib/apt/lists/*

# The sources the kernel and its modules are built from, each as its
# publisher released it: the kernel; from Jetson Linux 39.2.2 (JetPack
# 7.2), NVIDIA's GPU driver, the trees it stands on and the Jetson's device
# tree; and NVIDIA's open GPU kernel modules, one release, as NVIDIA tags
# it on GitHub. The stages below unpack them, and a published release
# carries them beside its images (`make sources`), as their licenses ask.
FROM scratch AS sources
ADD --checksum=sha256:92e118f37ec9971bb20f91144cc5907fac4af7899f60109681ce2462e0e22eec \
    https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-7.3.8.tar.xz /
ADD --checksum=sha256:fb61ed92f0447deb48016917fb76ba11efdf7c41f9e304d728399260439e6483 \
    https://gitlab.com/nvidia/nv-tegra/tegra/kernel-src/linux-nvgpu/-/archive/jetson_39.2.2_GA/linux-nvgpu-jetson_39.2.2_GA.tar.gz /
ADD --checksum=sha256:f23929d682057fa4ebe43baa733670df1dc349cd4472594c7ed79a65ab12afd7 \
    https://gitlab.com/nvidia/nv-tegra/linux-nv-oot/-/archive/jetson_39.2.2_GA/linux-nv-oot-jetson_39.2.2_GA.tar.gz /
ADD --checksum=sha256:e4045d588577e21602a05d128751dfb4ac25f9f3e2fa8987eb216a4fdefe826e \
    https://gitlab.com/nvidia/nv-tegra/linux-hwpm/-/archive/jetson_39.2.2_GA/linux-hwpm-jetson_39.2.2_GA.tar.gz /
ADD --checksum=sha256:699ee5ffce68e6f601f6263d188db024810a6ce54a0e94df72ce08afb6be63b0 \
    https://gitlab.com/nvidia/nv-tegra/device/hardware/nvidia/t23x-public-dts/-/archive/jetson_39.2.2_GA/t23x-public-dts-jetson_39.2.2_GA.tar.gz /
ADD --checksum=sha256:5c5aa142eb21ae06678720653035280276a65bfedc3049c23303c1ec43111292 \
    https://gitlab.com/nvidia/nv-tegra/device/hardware/nvidia/tegra-public-dts/-/archive/jetson_39.2.2_GA/tegra-public-dts-jetson_39.2.2_GA.tar.gz /
ADD --checksum=sha256:3342cfc0e91c7e9c63c1ba24bcb850881068f5cfaf4c7ec45ad954b49c5a14f2 \
    https://github.com/NVIDIA/open-gpu-kernel-modules/archive/refs/tags/580.196.07.tar.gz /open-gpu-kernel-modules-580.196.07.tar.gz

# The unpacked source. Changes only with the kernel version.
FROM toolchain AS source
COPY --from=sources /linux-7.3.8.tar.xz /linux.tar.xz
COPY patches/linux-*.patch /patches/
RUN mkdir /src \
 && tar -xJf /linux.tar.xz -C /src --strip-components=1 \
 && rm /linux.tar.xz \
 && for patch in /patches/*.patch; do patch -s -p1 -d /src < "$patch" || exit 1; done

# NVIDIA's GPU driver and the trees it stands on, the Jetson's device tree,
# and the GPU's firmware, from the same Jetson Linux, with our patches. The
# firmware is NVIDIA's package's ga10b folder and its license. (Other
# firmware a board needs, such as its Ethernet chip's, is its board file's
# firmware list, which xtask packs.) stamp names exactly these inputs, so
# nvgpu.sh knows when its copy is stale.
FROM toolchain AS nvidia
COPY --from=sources /linux-nvgpu-jetson_39.2.2_GA.tar.gz /tarballs/nvgpu.tar.gz
COPY --from=sources /linux-nv-oot-jetson_39.2.2_GA.tar.gz /tarballs/nvidia-oot.tar.gz
COPY --from=sources /linux-hwpm-jetson_39.2.2_GA.tar.gz /tarballs/hwpm.tar.gz
COPY --from=sources /t23x-public-dts-jetson_39.2.2_GA.tar.gz /tarballs/t23x.tar.gz
COPY --from=sources /tegra-public-dts-jetson_39.2.2_GA.tar.gz /tarballs/tegra.tar.gz
ADD --checksum=sha256:6f3c0239523aec6c2d385f24e856fdeaba0673df14592b22a29d1b1bfcf38630 \
    https://repo.download.nvidia.com/jetson/som/pool/main/n/nvidia-l4t-firmware/nvidia-l4t-firmware_39.2.2-20261112230500_arm64.deb /tarballs/firmware.deb
COPY patches/ /patches/
RUN for tree in nvgpu nvidia-oot hwpm t23x tegra; do \
      mkdir -p /nvidia/$tree \
   && tar -xzf /tarballs/$tree.tar.gz -C /nvidia/$tree --strip-components=1; \
    done \
 && for patch in /patches/*.patch; do \
      case "${patch##*/}" in \
        linux-*) ;; \
        nvidia-oot-*) patch -s -p1 -d /nvidia/nvidia-oot < "$patch" || exit 1 ;; \
        nvgpu-*) patch -s -p1 -d /nvidia/nvgpu < "$patch" || exit 1 ;; \
        *) echo "no tree for $patch" >&2; exit 1 ;; \
      esac; \
    done \
 && mkdir /deb && cd /deb && ar x /tarballs/firmware.deb \
 && tar -xf data.tar.* --wildcards '*lib/firmware/nvidia/ga10b/*' '*usr/share/doc/nvidia-l4t-firmware/copyright' \
 && mkdir -p /nvidia/firmware \
 && mv "$(find /deb -type d -path '*/lib/firmware/nvidia/ga10b')" /nvidia/firmware/ga10b \
 && cp "$(find /deb -name copyright)" /nvidia/firmware/ga10b/LICENSE \
 && cd / && rm -rf /deb \
 && sha256sum /tarballs/* /patches/* > /nvidia/stamp \
 && rm -rf /tarballs

# NVIDIA's open GPU kernel modules, its driver for discrete and server GPUs
# (the DGX Spark's GB10). stamp names them, so nvidia.sh knows when its copy
# is stale.
FROM toolchain AS nvidia-open
COPY --from=sources /open-gpu-kernel-modules-580.196.07.tar.gz /open.tar.gz
RUN mkdir -p /nvidia-open/source \
 && tar -xzf /open.tar.gz -C /nvidia-open/source --strip-components=1 \
 && sha256sum /open.tar.gz > /nvidia-open/stamp \
 && rm /open.tar.gz

# The build. Objects live in a cache mount that outlasts this layer, so a
# new initramfs only relinks the kernel, and a config change recompiles only
# what it affects. The cache is per version: objects from one kernel version
# never meet another's sources.
#
# Two builds at once would share the objects, so they take turns
# (`sharing=locked`). COPY keeps the initramfs file's own time, which can be
# older than the last image's packed copy, and make would keep that copy:
# touching it makes every build pack its own.
#
# An image with a driver set builds the kernel's modules too, then the
# set's against them, appends them and what they need to the initramfs as a
# second cpio archive, which the kernel unpacks after the first, and links
# again.
FROM source AS build
ARG INITRAMFS
ARG CMDLINE
ARG MODULES
ARG DEVICETREE
# The board's own kernel options over config's (its kconfig list), each
# CONFIG_<NAME>=<y, n, m or a value>, space-separated.
ARG KCONFIG
# How the kernel names itself, as the build's settings say: after its
# version (`uname -r`), such as -ouro-linux, set as CONFIG_LOCALVERSION
# alone (an argument named LOCALVERSION would be in make's environment
# too, and the kernel would add it twice); as built by, user@host, the
# board and the distribution; and when, the commit's time, so two builds of
# one tree name themselves alike.
ARG NAME_AFTER_VERSION
ARG BUILD_USER
ARG BUILD_HOST
ARG BUILD_TIMESTAMP
ENV KBUILD_BUILD_USER=${BUILD_USER} \
    KBUILD_BUILD_HOST=${BUILD_HOST} \
    KBUILD_BUILD_TIMESTAMP=${BUILD_TIMESTAMP} \
    KBUILD_BUILD_VERSION=1
COPY config /config
COPY *.sh *.devices /
COPY optee.dtsi /optee.dtsi
COPY --from=nvidia /nvidia /nvidia
COPY --from=nvidia-open /nvidia-open /nvidia-open
COPY --from=initramfs ${INITRAMFS} /initramfs.cpio
ARG CARGO_BUILD_JOBS
RUN --mount=type=cache,id=linux-7.3.8-arm64,target=/build,sharing=locked \
    touch /initramfs.cpio \
 && make -C /src O=/defaults ARCH=arm64 KCONFIG_ALLCONFIG=/config alldefconfig > /dev/null \
 && make -C /src O=/build ARCH=arm64 KCONFIG_ALLCONFIG=/config allnoconfig \
 && /src/scripts/config --file /build/.config \
      --set-str INITRAMFS_SOURCE /initramfs.cpio \
      --set-str CMDLINE "$CMDLINE" \
      --set-str LOCALVERSION "$NAME_AFTER_VERSION" \
      --disable CMDLINE_FROM_BOOTLOADER \
      --enable CMDLINE_FORCE \
 && for option in $KCONFIG; do \
      name="${option%%=*}"; setting="${option#*=}"; name="${name#CONFIG_}"; \
      case "$setting" in \
        y) /src/scripts/config --file /build/.config --enable "$name" ;; \
        n) /src/scripts/config --file /build/.config --disable "$name" ;; \
        m) /src/scripts/config --file /build/.config --module "$name" ;; \
        *) /src/scripts/config --file /build/.config --set-val "$name" "$setting" ;; \
      esac || exit 1; \
    done \
 && make -C /src O=/build ARCH=arm64 olddefconfig \
 && make -C /src O=/build ARCH=arm64 -j"${CARGO_BUILD_JOBS:-$(nproc)}" Image \
 && if [ -n "$MODULES" ]; then \
      make -C /src O=/build ARCH=arm64 -j"${CARGO_BUILD_JOBS:-$(nproc)}" modules \
   && sh "/$MODULES.sh" modules /modules-root \
   && (cd /modules-root && find . -mindepth 1 | sort | cpio -o -H newc -R 0:0 --reproducible --quiet) >> /initramfs.cpio \
   && make -C /src O=/build ARCH=arm64 -j"${CARGO_BUILD_JOBS:-$(nproc)}" Image; \
    fi \
 && mkdir /out \
 && cp /build/arch/arm64/boot/Image /out/BOOTAA64.EFI \
 && cp /build/.config /out/config \
 && cp /defaults/.config /out/defaults \
 && if [ -n "$DEVICETREE" ]; then sh /nvgpu.sh devicetree "$DEVICETREE" /out/devicetree.dtb; fi

FROM scratch
COPY --from=build /out/ /
