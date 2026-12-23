#!/bin/sh
# SPDX-License-Identifier: MPL-2.0

# NVIDIA's parts of the Jetson Orin Nano's image, built inside the kernel
# build (see Dockerfile), against the kernel in /build:
#
#   nvgpu.sh modules <root>      the GPU driver and what it stands on, as
#                                modules signed with the kernel build's key,
#                                into <root>/lib/modules, with the order to
#                                load them in and the devices they make
#                                (nvgpu.devices), and the GPU's firmware
#                                into <root>/lib/firmware
#   nvgpu.sh devicetree <dts> <dtb>
#                                NVIDIA's device tree <dts>, a path in its
#                                t23x tree, with OP-TEE's node (optee.dtsi),
#                                compiled to <dtb>
#
# The sources, from one Jetson Linux release, are in /nvidia (the Dockerfile's
# nvidia stage). They are built in a copy under /build/nvidia, the object
# cache, so a second build only compiles what changed.
set -eu

kernel=/build
work=$kernel/nvidia

# Every NVIDIA module, in the order to load them: each only after the ones
# it uses. drm_kms_helper is the kernel's own, which tegra-drm uses.
#   ivc_ext, tegra_hv: NVIDIA's hypervisor helpers, which do nothing on bare
#     metal, but the others call them
#   host1x, host1x-nvhost, host1x-fence: NVIDIA's host1x, the GPU's
#     syncpoints and fences
#   nvhwpm: hardware performance monitors, which tegra-drm uses
#   mc-utils: the memory controller's bandwidth requests
#   nvmap: the memory the GPU and CPU share
#   governor_pod_scaling, tegra_wmark: NVIDIA's devfreq governors, which
#     clock the GPU by its load, before the drivers that may use them.
#     (tegra-drm's engines use the kernel's own userspace governor,
#     DEVFREQ_GOV_USERSPACE: without it VIC fails to probe and its failure
#     leaves host1x's list of clients corrupt, a kernel BUG on the board.)
#   tegra-drm: NVIDIA's DRM driver, for the render node CUDA finds the GPU by
#   nvgpu: the GPU
ORDER="
nvidia-oot/drivers/firmware/tegra/ivc_ext.ko
nvidia-oot/drivers/virt/tegra/tegra_hv.ko
nvidia-oot/drivers/gpu/host1x/host1x.ko
nvidia-oot/drivers/gpu/host1x-nvhost/host1x-nvhost.ko
nvidia-oot/drivers/gpu/host1x-fence/host1x-fence.ko
hwpm/drivers/tegra/hwpm/nvhwpm.ko
nvidia-oot/drivers/platform/tegra/mc-utils/mc-utils.ko
nvidia-oot/drivers/video/tegra/nvmap/nvmap.ko
nvidia-oot/drivers/devfreq/governor_pod_scaling.ko
nvidia-oot/drivers/devfreq/tegra_wmark.ko
kernel:drivers/gpu/drm/drm_kms_helper.ko
nvidia-oot/drivers/gpu/drm/tegra/tegra-drm.ko
nvgpu/drivers/gpu/nvgpu/nvgpu.ko
"

# Modules built, checked and signed with the rest, but left out of
# /lib/modules/order, so init doesn't load them at boot: none now. (nvgpu
# was, while its probe seemed to hang the board, 2026-12-13: the hangs
# were the fTPM's, and its crash was the missing CMA.)
HELD="
"

# nvgpu's log: which of its debug messages it prints (gpu_dbg_* in its
# include/nvgpu/log_common.h, such as 0x43 for info, each function as it's
# entered, and clocks), set into its default; 0 prints none.
NVGPU_LOG_MASK=0

# The include paths and defines NVIDIA's top-level Makefiles give every
# module; each directory here is built on its own, so they're given here.
# CONFIG_HOST1X_HAVE_SYNCPT_BASE and CONFIG_DRM_TEGRA_HAVE_DISPLAY are what
# nvidia-oot's drivers/gpu/Makefile sets for Tegra SoCs: without the
# latter, host1x doesn't compile. -Werror is dropped: these sources warn on
# a compiler newer than NVIDIA's.
flags="-I$work/conftest -I$work/nvidia-oot/include -I$work/nvidia-oot/drivers/video/tegra/nvmap/include"
defines="-DCONFIG_HOST1X_HAVE_SYNCPT_BASE -DCONFIG_DRM_TEGRA_HAVE_DISPLAY"
symbols=$work/Module.symvers

# Builds the module directory $1 against the kernel, with the arguments
# after it, and adds the symbols it exports for the directories after it.
# Without UBSAN's checks: the kernel traps on any (UBSAN_TRAP), and
# NVIDIA's nvgpu trips a bounds check every boot (netlist.c, as others
# running it on mainline report), which would stop the GPU's probe. Our
# own kernel keeps them.
build() {
	dir=$1
	shift
	make -C $kernel M=$work/$dir ARCH=arm64 -j"${CARGO_BUILD_JOBS:-$(nproc)}" \
		CONFIG_TEGRA_OOT_MODULE=m ccflags-remove-y=-Werror UBSAN_SANITIZE=n \
		CONFIG_HOST1X_HAVE_SYNCPT_BASE=y CONFIG_DRM_TEGRA_HAVE_DISPLAY=y \
		srctree.nvidia-oot=$work/nvidia-oot srctree.nvidia=$work/nvidia-oot \
		srctree.hwpm=$work/hwpm srctree.nvconftest=$work/conftest \
		KBUILD_EXTRA_SYMBOLS=$symbols KCFLAGS="$flags $defines" "$@" modules
	cat $work/$dir/Module.symvers >> $symbols
}

modules() {
	root=$1

	# A fresh copy, and so a whole build, whenever the sources, the patches
	# or the kernel's config change. Kbuild alone doesn't rebuild every
	# object a config change touches here: with tracing switched on,
	# tegra-drm's trace.o, built before without tracepoints, was kept, and
	# the objects that call them were not, so they no longer linked.
	{ cat /nvidia/stamp; sha256sum $kernel/.config; } > $work.stamp
	if ! cmp -s $work.stamp $work/stamp; then
		rm -rf $work
		mkdir -p $work
		cp -a /nvidia/nvgpu /nvidia/nvidia-oot /nvidia/hwpm $work/
		cp $work.stamp $work/stamp
	fi

	# conftest probes the kernel's API and writes the headers that pick
	# each module's code paths. Its own Makefile adds -Werror, which turns
	# a warning into a failed probe.
	rm -rf $work/conftest
	mkdir -p $work/conftest/nvidia
	cp -a $work/nvidia-oot/scripts/conftest/. $work/conftest/nvidia/
	sed -i 's/ -Werror / /' $work/conftest/nvidia/Makefile
	make -s -j"${CARGO_BUILD_JOBS:-$(nproc)}" -f $work/conftest/nvidia/Makefile \
		src=$work/conftest/nvidia obj=$work/conftest/nvidia \
		NV_KERNEL_SOURCES=/src NV_KERNEL_OUTPUT=$kernel ARCH=arm64 >/dev/null
	# A probe every kernel since 6.3 passes: if it didn't, conftest itself
	# is broken, and every module would take the wrong paths.
	grep -rq '#define NV_IOMMU_MAP_HAS_GFP_ARG' $work/conftest/nvidia/conftest/

	: > $symbols
	build nvidia-oot/drivers/firmware/tegra obj-m=ivc_ext.o
	build nvidia-oot/drivers/virt/tegra obj-m=tegra_hv.o
	build nvidia-oot/drivers/gpu/host1x
	build nvidia-oot/drivers/platform/tegra/mc-utils
	build nvidia-oot/drivers/gpu/host1x-nvhost
	build nvidia-oot/drivers/gpu/host1x-fence
	build hwpm/drivers/tegra/hwpm
	# tegra-drm without display: the Orin's display isn't driven here.
	build nvidia-oot/drivers/gpu/drm/tegra CONFIG_DRM_TEGRA_HAVE_DISPLAY= \
		KCFLAGS="$flags -DCONFIG_HOST1X_HAVE_SYNCPT_BASE"
	# nvmap without NvSciIpc or handles as IDs, which only matter under
	# NVIDIA's hypervisor.
	build nvidia-oot/drivers/video/tegra/nvmap NVMAP_CONFIG_HANDLE_AS_ID=n NVMAP_CONFIG_SCIIPC=n
	build nvidia-oot/drivers/devfreq
	# Syncpoints through NVIDIA's host1x above.
	sed -i "s/^#define NVGPU_DEFAULT_DBG_MASK.*/#define NVGPU_DEFAULT_DBG_MASK U64($NVGPU_LOG_MASK)/" \
		$work/nvgpu/drivers/gpu/nvgpu/include/nvgpu/log_common.h
	build nvgpu/drivers/gpu/nvgpu CONFIG_TEGRA_GK20A_NVHOST=y CONFIG_TEGRA_GK20A_NVHOST_HOST1X=y

	# Every symbol every module uses must come from the kernel or from a
	# module before it.
	awk -F'\t' '{print $2}' $kernel/Module.symvers $symbols | sort -u > $work/known
	# A kernel module of ORDER the config builds in, as a board's own
	# option can make it (the Spark's simpledrm selects drm_kms_helper),
	# isn't a file to ship: it's in the kernel, its symbols among the
	# kernel's, which the check below still holds every module to.
	shipped=""
	for name in $ORDER; do
		case $name in
		kernel:*)
			if [ ! -f "$(path "$name")" ]; then
				echo "nvgpu.sh: ${name#kernel:} is built into the kernel; not shipped as a module"
				continue
			fi
			;;
		esac
		shipped="$shipped $name"
	done
	for name in $shipped; do
		nm -u "$(path "$name")" | awk '$1 == "U" {print $2}' | sort -u |
			comm -23 - $work/known > $work/unresolved
		if [ -s $work/unresolved ]; then
			echo "nvgpu.sh: $name uses symbols nothing exports:" >&2
			cat $work/unresolved >&2
			exit 1
		fi
	done

	# Each module stripped of its debug information, then signed with the
	# kernel build's key, which the kernel takes and no other.
	mkdir -p $root/lib/modules
	: > $root/lib/modules/order
	for name in $shipped; do
		file=$root/lib/modules/$(basename "$name")
		strip --strip-debug -o "$file" "$(path "$name")"
		$kernel/scripts/sign-file sha512 $kernel/certs/signing_key.pem \
			$kernel/certs/signing_key.x509 "$file"
		case "$HELD" in
		*"$name"*) ;;
		*) echo "/lib/modules/$(basename "$name")" >> $root/lib/modules/order ;;
		esac
	done
	# What init makes and gives of what they drive.
	cp /nvgpu.devices $root/lib/modules/devices

	# The GPU's firmware, where nvgpu asks for it, with NVIDIA's license,
	# which lets it be passed on with an open source kernel when the
	# license goes with it.
	mkdir -p $root/lib/firmware/nvidia
	cp -a /nvidia/firmware/ga10b $root/lib/firmware/nvidia/ga10b
}

# Where the module $1 of ORDER was built.
path() {
	case $1 in
	kernel:*) echo "$kernel/${1#kernel:}" ;;
	*) echo "$work/$1" ;;
	esac
}

devicetree() {
	dts=/nvidia/t23x/$1
	out=$2
	make -s -C /src O=$kernel ARCH=arm64 scripts_dtc
	cpp -nostdinc -undef -D__DTS__ -x assembler-with-cpp \
		-I /nvidia/t23x -I /nvidia/t23x/nv-platform \
		-I /nvidia/t23x/include/kernel -I /nvidia/t23x/include/nvidia-oot \
		-I /nvidia/tegra/include/kernel -I /nvidia/tegra/include/nvidia-oot \
		-I /src/scripts/dtc/include-prefixes -I /src/include \
		-o "$out.pp" "$dts"
	# OP-TEE, which every Jetson runs and neither tree describes.
	cat /optee.dtsi >> "$out.pp"
	# NVIDIA's tree warns about its own nodes in ways that don't matter
	# to the kernel: unit addresses and bus nodes. NVIDIA's UEFI edits
	# whatever tree is installed, in place, as soon as it's installed
	# (edk2-nvidia's DxeDtPlatformDtbKernelLoaderLib, UpdateFdt): it
	# applies its board's overlays, which need the tree's symbols (-@), as
	# NVIDIA builds it, and takes out the cores, GPU parts and engines the
	# module has fused off, enables OP-TEE's and the fTPM's nodes, adds
	# the board's serial number and more. Each edit needs room inside the
	# tree, which dtc leaves none of, and an overlay that runs out of room
	# leaves the tree destroyed, which the kernel's EFI stub then refuses
	# ("Invalid header detected on UEFI supplied FDT"). So 1 MiB of room
	# (-p), as NVIDIA's own copy has four times the tree's size.
	$kernel/scripts/dtc/dtc -q -@ -p 1048576 -I dts -O dtb -o "$out" "$out.pp"
	rm "$out.pp"
}

"$@"
