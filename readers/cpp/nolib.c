/* Compression that clang's libraries name and this program never uses. */
#include <stdlib.h>
#include <stdio.h>
#define NEVER(n) void n(void) { fputs("called without being there: " #n "\n", stderr); fflush(stderr); abort(); }
NEVER(compress2) NEVER(compressBound) NEVER(uncompress) NEVER(zError)
NEVER(ZSTD_compressBound) NEVER(ZSTD_compressCCtx) NEVER(ZSTD_compress2) NEVER(ZSTD_createCCtx) NEVER(ZSTD_freeCCtx) NEVER(ZSTD_CCtx_setParameter) NEVER(ZSTD_decompress) NEVER(ZSTD_getErrorName) NEVER(ZSTD_isError)
/* Older MSVC libraries lack these five functions. Let the linker use ours only for unresolved names. */
#ifdef _MSC_VER
#pragma comment(linker, "/alternatename:__std_search_1=search_1")
#pragma comment(linker, "/alternatename:__std_find_end_1=find_end_1")
#pragma comment(linker, "/alternatename:__std_find_first_of_trivial_pos_1=find_first_of_trivial_pos_1")
#pragma comment(linker, "/alternatename:__std_remove_1=remove_1")
#pragma comment(linker, "/alternatename:__std_remove_8=remove_8")
#include <stdint.h>
#include <string.h>
const void* search_1(const void* a, const void* z, const void* n, size_t c) {
    const char* p = a; if (!c) return a;
    for (; (size_t)((const char*)z - p) >= c; ++p) if (!memcmp(p, n, c)) return p;
    return z;
}
const void* find_end_1(const void* a, const void* z, const void* n, size_t c) {
    size_t s = (const char*)z - (const char*)a; if (!c || s < c) return z;
    for (size_t i = s - c + 1; i-- > 0;) if (!memcmp((const char*)a + i, n, c)) return (const char*)a + i;
    return z;
}
size_t find_first_of_trivial_pos_1(const void* h, size_t hc, const void* n, size_t nc) {
    for (size_t i = 0; i < hc; ++i) if (nc && memchr(n, ((const unsigned char*)h)[i], nc)) return i;
    return (size_t)-1;
}
void* remove_1(void* a, void* z, uint8_t v) { uint8_t *o = a; for (uint8_t* p = a; p != (uint8_t*)z; ++p) if (*p != v) *o++ = *p; return o; }
void* remove_8(void* a, void* z, uint64_t v) { uint64_t *o = a; for (uint64_t* p = a; p != (uint64_t*)z; ++p) if (*p != v) *o++ = *p; return o; }
#endif
/* zlib's checksum, which the code generator uses for names. */
unsigned long crc32(unsigned long crc, const unsigned char* data, unsigned int size) {
    if (!data) return 0;
    crc = ~crc & 0xFFFFFFFFul;
    while (size--) { crc ^= *data++; for (int i = 0; i < 8; ++i) crc = (crc >> 1) ^ (0xEDB88320ul & (0ul - (crc & 1ul))); }
    return ~crc & 0xFFFFFFFFul;
}
