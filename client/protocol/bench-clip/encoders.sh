#!/usr/bin/env bash
# Build only at package build time. The installed client never fetches media or code.
set -euo pipefail
recipe=$PWD/encoders.sh
if [[ $HOST == *windows* ]]; then
  export PATH="/usr/bin:$PATH"
  CC=${CC//\\//}
  AR=${AR//\\//}
  CFLAGS=${CFLAGS//\\//}
fi
cd "$OUT_DIR"
if command -v sha256sum >/dev/null; then hash=(sha256sum); else hash=(shasum -a 256); fi
# OUT_DIR survives Cargo rebuilds. Never reuse objects from a different recipe.
key=$(cat "$recipe" <(printf '%s\n' "$CC" "$CFLAGS" "$AR") | "${hash[@]}" | cut -c1-16)
mkdir -p "$key"
cd "$key"
jobs=3
fetch() {
  local file=$1.tar.gz
  if [[ -n ${NIGHTJAR_BENCH_SOURCES:-} ]]; then
    file="${NIGHTJAR_BENCH_SOURCES//\\//}/$file"
  elif [[ ! -f $file ]]; then
    curl -fsSL --retry 3 "$2" -o "$file.part"
    echo "$3  $file.part" | "${hash[@]}" -c -
    mv "$file.part" "$file"
  fi
  echo "$3  $file" | "${hash[@]}" -c -
  if [[ ! -f $1/.extracted ]]; then
    tar -xzf - < "$file"
    touch "$1/.extracted"
  fi
}
rev=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
fetch x264-$rev https://codeload.github.com/mirror/x264/tar.gz/$rev cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9
fetch x265_4.1 https://bitbucket.org/multicoreware/x265_git/downloads/x265_4.1.tar.gz a31699c6a89806b74b0151e5e6a7df65de4b49050482fe5ebf8a4379d7af8f29
fetch libaom-3.12.1 https://storage.googleapis.com/aom-releases/libaom-3.12.1.tar.gz 9e9775180dec7dfd61a79e00bda3809d43891aee6b2e331ff7f26986207ea22e
# CMake 4 removed the OLD policies requested by x265 4.1.
sed -i.bak -e '/cmake_policy(SET CMP0025 OLD)/d' -e '/cmake_policy(SET CMP0054 OLD)/d' x265_4.1/source/CMakeLists.txt
opts=(-DCMAKE_BUILD_TYPE=Release -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_POLICY_VERSION_MINIMUM=3.5)
host=()
case "$TARGET" in
  *apple-darwin)
    arch=${TARGET%%-*}; arch=${arch/aarch64/arm64}
    opts+=("-DCMAKE_OSX_ARCHITECTURES=$arch")
    host=(--host="${TARGET%%-*}-apple-darwin") ;;
  *apple-ios*|*apple-tvos*)
    sdk=iphoneos; sys=iOS; min=16.0
    if [[ $TARGET == *tvos* ]]; then sdk=appletvos; sys=tvOS; min=17.0; fi
    if [[ $TARGET == *sim || $TARGET == x86_64* ]]; then sdk=${sdk%os}simulator; fi
    arch=${TARGET%%-*}; arch=${arch/aarch64/arm64}
    opts+=("-DCMAKE_SYSTEM_NAME=$sys" "-DCMAKE_OSX_SYSROOT=$sdk" "-DCMAKE_OSX_ARCHITECTURES=$arch" "-DCMAKE_OSX_DEPLOYMENT_TARGET=$min")
    host=(--host="${TARGET%%-*}-apple-darwin") ;;
  *android*)
    ndk=${ANDROID_NDK_HOME:-${CC%/toolchains/*}}
    ndk=${ndk//\\//}
    if [[ $HOST == *windows* ]]; then opts+=(-G Ninja); fi
    case "$TARGET" in aarch64*) abi=arm64-v8a;; arm*) abi=armeabi-v7a;; i686*) abi=x86;; *) abi=x86_64;; esac
    opts+=("-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake" "-DANDROID_ABI=$abi" -DANDROID_PLATFORM=android-21)
    host=(--host="${TARGET%%-*}-linux-gnu") ;;
  *windows-gnu*) opts+=(-G Ninja);;
esac
mkdir -p avc
if [[ ! -f libx264.a ]]; then
  (cd avc && ../x264-$rev/configure "${host[@]}" --disable-cli --disable-asm --disable-opencl --enable-static --enable-pic --bit-depth=8 --chroma-format=420 && make -j"$jobs")
  cp avc/libx264.a .
  cp x264-$rev/x264.h avc/
fi
hevc=(-DENABLE_ASSEMBLY=OFF -DENABLE_NEON=OFF -DENABLE_SHARED=OFF -DENABLE_CLI=OFF -DENABLE_LIBNUMA=OFF)
build() {
  local src=$1 dir=$2 build_target=$3 lib=$4 dest=$5
  shift 5
  if [[ ! -f $dest ]]; then
    "${CMAKE:-cmake}" -S "$src" -B "$dir" "${opts[@]}" "$@"
    "${CMAKE:-cmake}" --build "$dir" --target "$build_target" --parallel "$jobs"
    cp "$dir/$lib" "$dest"
  fi
}
build x265_4.1/source main10 x265-static libx265.a libx265_main10.a "${hevc[@]}" -DHIGH_BIT_DEPTH=ON -DEXPORT_C_API=OFF
build x265_4.1/source main x265-static libx265.a libx265.a "${hevc[@]}" -DEXTRA_LIB=x265_main10.a -DLINKED_10BIT=ON
build libaom-3.12.1 av1 aom libaom.a libaom.a -DAOM_TARGET_CPU=generic -DCONFIG_REALTIME_ONLY=1 -DCONFIG_AV1_DECODER=0 -DENABLE_TESTS=OFF -DENABLE_EXAMPLES=OFF -DENABLE_TOOLS=OFF -DENABLE_DOCS=OFF
printf "%s" "$key" > ../encoder-dir
