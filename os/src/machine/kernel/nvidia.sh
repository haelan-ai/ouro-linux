#!/bin/sh
# SPDX-License-Identifier: MPL-2.0

# NVIDIA's GPU driver for discrete and server GPUs, such as the DGX Spark's
# GB10: NVIDIA's open GPU kernel modules, built inside the kernel build
# (see Dockerfile), against the kernel in /build:
#
#   nvidia.sh modules <root>     the driver, nvidia.ko, and its unified
#                                memory, nvidia-uvm.ko, which CUDA needs, as
#                                modules signed with the kernel build's key,
#                                into <root>/lib/modules, with the order to
#                                load them in and the devices they make
#                                (nvidia.devices)
#
# The GPU's own firmware, GSP, which the driver loads when the GPU is first
# opened, isn't here: it's tens of MiB, and comes with the CUDA extension.
#
# The sources, one release, are in /nvidia-open (the Dockerfile's
# nvidia-open stage). They are built in a copy under /build/nvidia-open,
# the object cache, so a second build only compiles what changed.
set -eu

kernel=/build
work=$kernel/nvidia-open

# The modules, in the order to load them: the driver, then its unified
# memory, which uses it. Not nvidia-modeset or nvidia-drm: the console is
# the firmware's framebuffer (simpledrm), and CUDA needs neither.
ORDER="
kernel-open/nvidia.ko
kernel-open/nvidia-uvm.ko
"

modules() {
	root=$1

	# A fresh copy, and so a whole build, whenever the sources or the
	# kernel's config change, as nvgpu.sh does: Kbuild alone doesn't
	# rebuild every object a config change touches.
	{ cat /nvidia-open/stamp; sha256sum $kernel/.config; } > $work.stamp
	if ! cmp -s $work.stamp $work/stamp; then
		rm -rf $work
		mkdir -p $work
		cp -a /nvidia-open/source/. $work/
		cp $work.stamp $work/stamp
	fi

	# NVIDIA's top-level build: the driver's core first (src/nvidia), then
	# the kernel modules around it, with the kernel's own kbuild. Without
	# UBSAN's checks, as for nvgpu: the kernel traps on any (UBSAN_TRAP),
	# and a vendor driver's harmless one would stop the GPU's probe. Our
	# own kernel keeps them.
	make -C $work -j"${CARGO_BUILD_JOBS:-$(nproc)}" SYSSRC=/src SYSOUT=$kernel ARCH=arm64 \
		NV_KERNEL_MODULES="nvidia nvidia-uvm" UBSAN_SANITIZE=n modules

	# Every symbol every module uses must come from the kernel or from a
	# module before it.
	awk -F'\t' '{print $2}' $kernel/Module.symvers $work/kernel-open/Module.symvers |
		sort -u > $work/known
	for name in $ORDER; do
		nm -u "$work/$name" | awk '$1 == "U" {print $2}' | sort -u |
			comm -23 - $work/known > $work/unresolved
		if [ -s $work/unresolved ]; then
			echo "nvidia.sh: $name uses symbols nothing exports:" >&2
			cat $work/unresolved >&2
			exit 1
		fi
	done

	# Each module stripped of its debug information, then signed with the
	# kernel build's key, which the kernel takes and no other.
	mkdir -p $root/lib/modules
	: > $root/lib/modules/order
	for name in $ORDER; do
		file=$root/lib/modules/$(basename "$name")
		strip --strip-debug -o "$file" "$work/$name"
		$kernel/scripts/sign-file sha512 $kernel/certs/signing_key.pem \
			$kernel/certs/signing_key.x509 "$file"
		echo "/lib/modules/$(basename "$name")" >> $root/lib/modules/order
	done
	# What init makes and gives of what they drive.
	cp /nvidia.devices $root/lib/modules/devices
	# The modules' license, which goes with them.
	cp $work/COPYING $root/lib/modules/nvidia.COPYING
}

"$@"
