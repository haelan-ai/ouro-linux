// SPDX-License-Identifier: MPL-2.0
// Exercise the same bounded reader as the adapter without a GPU.
#include "reference.cpp"
#include <cassert>
int main() {
    auto file = tmpfile();
    assert(file && fwrite("leftGGUFright", 1, 13, file) == 13 && !fflush(file));
    range r{fileno(file), 4, 4, 0};
    cookie_io_functions_t io{read_part, nullptr, seek_part, nullptr};
    auto view = fopencookie(&r, "r", io);
    char bytes[8]{};
    assert(view && fread(bytes, 1, 8, view) == 4);
    assert(std::equal(bytes, bytes + 4, "GGUF") && feof(view));
    assert(fseeko(view, -1, SEEK_END) == 0 && getc(view) == 'F');
    assert(fseeko(view, 0, SEEK_SET) == 0 && getc(view) == 'G');
    off64_t off = INT64_MIN;
    assert(seek_part(&r, &off, SEEK_CUR) == -1);
    off = 1;
    assert(seek_part(&r, &off, SEEK_END) == -1);
    fclose(view);
    fclose(file);
}
