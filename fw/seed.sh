#!/usr/bin/env bash
# Shared helpers for bootstrapping the self-hosted compiler.

# Compile the checked-in self-hosted C source bundle for this platform into
# a seed compiler binary.
# usage: ocelot_build_seed <output> <repo-root>
ocelot_build_seed() {
	local out="$1"
	local root="$2"
	local os_name bundle
	local -a ld_flags=()

	os_name="$(uname -s 2>/dev/null || echo unknown)"
	case "$os_name" in
	Darwin)
		bundle="$root/generated/ocelot_darwin.c"
		ld_flags=(-lm)
		;;
	Linux)
		bundle="$root/generated/ocelot_linux.c"
		ld_flags=(-lpthread -lm)
		;;
	MINGW* | MSYS* | CYGWIN*)
		bundle="$root/generated/ocelot_win.c"
		ld_flags=(-lws2_32 -lm)
		;;
	*)
		echo "error: unsupported operating system for seed bootstrap: $os_name" >&2
		return 2
		;;
	esac

	if [ ! -f "$bundle" ]; then
		echo "error: seed C source not found: $bundle" >&2
		return 2
	fi

	local cc="${CC:-}" candidate
	if [ -z "$cc" ]; then
		for candidate in cc clang gcc gcc.exe x86_64-w64-mingw32-gcc.exe x86_64-w64-mingw32-gcc; do
			if command -v "$candidate" >/dev/null 2>&1; then
				cc="$candidate"
				break
			fi
		done
	fi
	if [ -z "$cc" ]; then
		echo "error: no C compiler found (set CC to a C11 compiler)" >&2
		return 2
	fi

	echo "compiling seed compiler from $bundle with $cc"
	"$cc" -std=c11 -O2 -w -fno-strict-aliasing -o "$out" "$bundle" "${ld_flags[@]}"
	if [ ! -x "$out" ]; then
		echo "error: seed compilation did not produce an executable: $out" >&2
		return 1
	fi
}
