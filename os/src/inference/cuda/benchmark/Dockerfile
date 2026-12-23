# SPDX-License-Identifier: MPL-2.0
# Only the explicit Spark benchmark build uses this Dockerfile.
# b13681, the source revision of the CPU trace exporter. Compile one
# architecture for the GB10. Keep CUDA 13.0 in step with the 580 driver.
FROM nvidia/cuda:13.0.2-devel-ubuntu24.04@sha256:450d11555d20ac8ebbbc13ebf17589c2bd42869171a90179ce7098b4a5e64c6a AS build
ADD --checksum=sha256:0634996f918b3bab11f45522899c81c987b09c9a64d15f6a0d2bb51c42099534 \
    https://github.com/Kitware/CMake/releases/download/v4.1.2/cmake-4.1.2-linux-aarch64.tar.gz /cmake.tgz
ADD --checksum=sha256:eb50c0a9eb424c87c7b091691f1b8afd17bad00ffbd437df04638d5fd6591fa0 \
    https://codeload.github.com/ggml-org/llama.cpp/tar.gz/1d113fe07aaf9ab8cd2348b386df10c6df711374 /llama.tgz
RUN mkdir /source /cmake \
 && tar xzf /cmake.tgz --strip-components=1 -C /cmake \
 && tar xzf /llama.tgz --strip-components=1 -C /source
ENV PATH="/cmake/bin:$PATH"
RUN cmake -S /source -B /build -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_CUDA_ARCHITECTURES=121-real -DGGML_CUDA=ON -DGGML_NATIVE=OFF \
    -DGGML_CUDA_NCCL=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF \
    -DLLAMA_BUILD_COMMON=OFF -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF \
    -DLLAMA_BUILD_SERVER=OFF -DLLAMA_BUILD_TOOLS=OFF -DLLAMA_BUILD_APP=OFF \
    -DLLAMA_OPENSSL=OFF -DBUILD_SHARED_LIBS=ON \
 && cmake --build /build --target llama -j6

FROM build AS adapter
COPY reference.cpp test.cpp /
# Only the build and CPU reader test use the link stub. The packaged
# driver belongs to the signed board extension.
RUN mkdir /stubs && ln -s /usr/local/cuda/lib64/stubs/libcuda.so /stubs/libcuda.so.1
ENV LD_LIBRARY_PATH=/build/bin:/usr/local/cuda/lib64:/stubs
RUN g++ -std=c++17 -O2 -fPIC -shared -Wno-deprecated-declarations \
      -I/source/include -I/source/ggml/include -I/usr/local/cuda/include \
      /reference.cpp -L/build/bin -L/usr/local/cuda/lib64 \
      -Wl,-z,defs -lllama -lggml -lggml-base -lcudart -o /build/bin/libreference.so \
 && g++ -std=c++17 -O2 -Wno-deprecated-declarations \
      -I/source/include -I/source/ggml/include -I/usr/local/cuda/include \
      /test.cpp -L/build/bin -L/usr/local/cuda/lib64 -Wl,-rpath-link,/build/bin:/stubs \
      -lllama -lggml -lggml-base -lcudart -o /test \
 && /test
RUN mkdir /out && cd /out \
 && cp /build/bin/libreference.so . \
 && ldd libreference.so > /dependencies \
 && cat /dependencies \
 && ! grep -q 'not found' /dependencies \
 && awk '$1 ~ /^lib(llama|ggml|cudart|cublas|stdc[+][+]|gomp)/ && $2 == "=>" {print $1,$3}' /dependencies > /files \
 && while read name path; do cp -L "$path" "$name"; done < /files \
 && test -f libggml-cuda.so.1 && test -f libcublasLt.so.13 \
 && cp /source/LICENSE LICENSE.llama.cpp \
 && cp /usr/share/doc/cuda-cudart-13-0/copyright LICENSE.cudart \
 && cp /usr/share/doc/libcublas-13-0/copyright LICENSE.cublas \
 && cp /usr/share/doc/libstdc++6/copyright LICENSE.libstdc++ \
 && du -h *
FROM scratch AS libraries
# The Rust link step sees the stub. Only /lib goes in the image.
COPY --from=adapter /usr/local/cuda/targets/sbsa-linux/lib/stubs/libcuda.so /libcuda.so.1
COPY --from=adapter /usr/local/cuda/targets/sbsa-linux/lib/stubs/libcuda.so /libcuda.so
COPY --from=adapter /out/ /lib/
