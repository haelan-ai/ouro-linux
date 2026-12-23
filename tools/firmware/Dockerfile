# SPDX-License-Identifier: MPL-2.0

# The machine's UEFI firmware and the host's Secure Boot tools.
#
# QEMU ships EDK2's firmware for arm64 built without Secure Boot, and
# Debian's build, which has it, hangs under macOS's hypervisor. So this
# builds EDK2 itself: the release QEMU bundles (edk2-stable202408), the
# same ArmVirtQemu platform, with Secure Boot and the TPM switched on and
# without the UEFI shell.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS edk2
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential ca-certificates git iasl nasm python3 python-is-python3 uuid-dev \
 && rm -rf /var/lib/apt/lists/*
ARG EDK2_COMMIT=b158dad150bf02879668f72ce306445250838201
RUN git clone --filter=blob:none https://github.com/tianocore/edk2.git /edk2 \
 && cd /edk2 \
 && git checkout --quiet "$EDK2_COMMIT" \
 && git config --file .gitmodules --get-regexp 'submodule\..*\.path' | cut -d' ' -f2 \
    | grep -v UnitTestFrameworkPkg | xargs git submodule update --init --depth 1
# The UEFI shell is left out of the firmware: Secure Boot still checks what
# it loads, but it would hand anyone at the console a way to change boot
# variables.
RUN cd /edk2 \
 && sed -i '/ShellPkg\//d; /LinuxInitrdDynamicShellCommand/d' ArmVirtPkg/ArmVirtQemuFvMain.fdf.inc \
 && make -C BaseTools -j"$(nproc)" \
 && . ./edksetup.sh \
 && build -a AARCH64 -t GCC5 -b RELEASE -n "$(nproc)" -p ArmVirtPkg/ArmVirtQemu.dsc \
      -D SECURE_BOOT_ENABLE=TRUE -D TPM2_ENABLE=TRUE -D TPM2_CONFIG_ENABLE=TRUE \
      -D FIRMWARE_VER=edk2-stable202408 \
 && mkdir /firmware \
 && cp Build/ArmVirtQemu-AARCH64/RELEASE_GCC5/FV/QEMU_EFI.fd /firmware/code.fd \
 && cp Build/ArmVirtQemu-AARCH64/RELEASE_GCC5/FV/QEMU_VARS.fd /firmware/vars.fd \
 && truncate -s 64M /firmware/code.fd /firmware/vars.fd

# The tools, all official Debian packages: openssl makes the keys,
# sbsigntool signs each UKI, and virt-firmware enrolls the keys in a
# machine's UEFI variables. `cargo xtask` runs them here, with target/
# mounted at /work.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN apt-get update \
 && apt-get install -y --no-install-recommends openssl sbsigntool python3-virt-firmware cryptsetup-bin \
 && rm -rf /var/lib/apt/lists/*
COPY --from=edk2 /firmware /firmware
WORKDIR /work
