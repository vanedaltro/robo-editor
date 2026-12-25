// What the C and C++ headers give every sketch. [[name]] marks what the interpreter
// does by itself, in native.rs.
#pragma once
typedef signed char int8_t;
typedef unsigned char uint8_t;
typedef short int16_t;
typedef unsigned short uint16_t;
typedef int int32_t;
typedef unsigned int uint32_t;
typedef long long int64_t;
typedef unsigned long long uint64_t;
typedef int8_t int_least8_t;
typedef uint8_t uint_least8_t;
typedef int16_t int_least16_t;
typedef uint16_t uint_least16_t;
typedef int int_fast8_t;
typedef unsigned uint_fast8_t;
typedef int int_fast16_t;
typedef unsigned uint_fast16_t;
typedef int32_t int_fast32_t;
typedef uint32_t uint_fast32_t;
typedef unsigned int size_t;
typedef int ssize_t;
typedef int ptrdiff_t;
typedef int intptr_t;
typedef unsigned int uintptr_t;
#define NULL 0
#define INT8_MIN (-128)
#define INT8_MAX 127
#define UINT8_MAX 255
#define INT16_MIN (-32768)
#define INT16_MAX 32767
#define UINT16_MAX 65535
#define INT32_MIN (-2147483647 - 1)
#define INT32_MAX 2147483647
#define UINT32_MAX 4294967295U
#define INT64_MIN (-9223372036854775807LL - 1)
#define INT64_MAX 9223372036854775807LL
#define UINT64_MAX 18446744073709551615ULL
#define CHAR_BIT 8
#define SCHAR_MIN INT8_MIN
#define SCHAR_MAX INT8_MAX
#define UCHAR_MAX UINT8_MAX
#define CHAR_MIN 0
#define CHAR_MAX 255
#define SHRT_MIN INT16_MIN
#define SHRT_MAX INT16_MAX
#define USHRT_MAX UINT16_MAX
#define INT_MIN INT32_MIN
#define INT_MAX INT32_MAX
#define UINT_MAX UINT32_MAX
#define LONG_MIN (-2147483647L - 1)
#define LONG_MAX 2147483647L
#define ULONG_MAX 4294967295UL
#define LLONG_MIN INT64_MIN
#define LLONG_MAX INT64_MAX
#define ULLONG_MAX UINT64_MAX
#define SIZE_MAX UINT32_MAX
#define RAND_MAX 2147483647
#define FLT_MAX 3.402823466e+38F
#define FLT_MIN 1.175494351e-38F
#define FLT_EPSILON 1.192092896e-07F
#define DBL_MAX 1.7976931348623157e+308
#define DBL_MIN 2.2250738585072014e-308
#define DBL_EPSILON 2.2204460492503131e-16
#define M_PI 3.14159265358979323846
#define M_PI_2 1.57079632679489661923
#define M_PI_4 0.78539816339744830962
#define M_TWOPI 6.28318530717958647692
#define M_E 2.7182818284590452354
#define M_LN2 0.69314718055994530942
#define M_LN10 2.30258509299404568402
#define M_SQRT2 1.41421356237309504880
#define NAN (0.0f / 0.0f)
#define INFINITY (1.0f / 0.0f)
#define PRId32 "d"
#define PRIu32 "u"
#define PRIx32 "x"
#define PRId64 "lld"
#define PRIu64 "llu"
#define assert(x) ((void)(x))

[[size]] size_t strlen(const char *s);
[[compare]] int strcmp(const char *a, const char *b);
[[compare_some]] int strncmp(const char *a, const char *b, size_t n);
[[compare_loose]] int strcasecmp(const char *a, const char *b);
[[copy_text]] char *strcpy(char *to, const char *from);
[[copy_some]] char *strncpy(char *to, const char *from, size_t n);
inline size_t strlcpy(char *to, const char *from, size_t n) {
  size_t all = strlen(from), i = 0;
  if (n) { for (; i + 1 < n && from[i]; i++) to[i] = from[i]; to[i] = 0; }
  return all;
}
inline char *strcat(char *to, const char *from) { strcpy(to + strlen(to), from); return to; }
inline char *strncat(char *to, const char *from, size_t n) {
  char *end = to + strlen(to);
  while (n-- && *from) *end++ = *from++;
  *end = 0;
  return to;
}
[[find_char]] char *strchr(const char *s, int c);
[[find_last_char]] char *strrchr(const char *s, int c);
[[find_text]] char *strstr(const char *s, const char *what);
inline char *strtok(char *s, const char *between) {
  static char *next = nullptr;
  if (s) next = s;
  if (!next) return nullptr;
  while (*next && strchr(between, *next)) next++;
  if (!*next) { next = nullptr; return nullptr; }
  char *start = next;
  while (*next && !strchr(between, *next)) next++;
  if (*next) *next++ = 0; else next = nullptr;
  return start;
}
[[fill]] void *memset(void *to, int value, size_t n);
[[copy]] void *memcpy(void *to, const void *from, size_t n);
[[copy]] void *memmove(void *to, const void *from, size_t n);
[[compare_bytes]] int memcmp(const void *a, const void *b, size_t n);
[[to_whole]] long atol(const char *s);
[[to_whole]] int atoi(const char *s);
[[to_real]] double atof(const char *s);
[[parse_whole]] long strtol(const char *s, char **end, int base);
[[parse_whole_unsigned]] unsigned long strtoul(const char *s, char **end, int base);
[[parse_real]] double strtod(const char *s, char **end);
inline float strtof(const char *s, char **end) { return strtod(s, end); }
[[print_to]] int sprintf(char *to, const char *format, ...);
[[print_to_some]] int snprintf(char *to, size_t size, const char *format, ...);
[[scan]] int sscanf(const char *s, const char *format, ...);
[[allocate]] void *malloc(size_t n);
[[free]] void free(void *p);
inline void *calloc(size_t n, size_t size) { void *p = malloc(n * size); if (p) memset(p, 0, n * size); return p; }
[[resize]] void *realloc(void *p, size_t n);
inline void qsort(void *all, size_t n, size_t size, int (*compare)(const void *, const void *)) {
  char *v = (char *)all;
  for (size_t gap = n / 2; gap > 0; gap /= 2)
    for (size_t i = gap; i < n; i++)
      for (size_t j = i; j >= gap && compare(v + (j - gap) * size, v + j * size) > 0; j -= gap)
        for (size_t k = 0; k < size; k++) {
          char c = v[j * size + k];
          v[j * size + k] = v[(j - gap) * size + k];
          v[(j - gap) * size + k] = c;
        }
}
[[dice]] uint32_t esp_random();
inline int rand() { return esp_random() >> 1; }
[[seed]] void srand(unsigned seed);
[[stop]] void abort();

inline int isdigit(int c) { return c >= '0' && c <= '9'; }
inline int isupper(int c) { return c >= 'A' && c <= 'Z'; }
inline int islower(int c) { return c >= 'a' && c <= 'z'; }
inline int isalpha(int c) { return isupper(c) || islower(c); }
inline int isalnum(int c) { return isalpha(c) || isdigit(c); }
inline int isspace(int c) { return c == ' ' || (c >= 9 && c <= 13); }
inline int isxdigit(int c) { return isdigit(c) || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'); }
inline int isprint(int c) { return c >= 32 && c < 127; }
inline int ispunct(int c) { return c > 32 && c < 127 && !isalnum(c); }
inline int tolower(int c) { return isupper(c) ? c + 32 : c; }
inline int toupper(int c) { return islower(c) ? c - 32 : c; }

inline bool isnan(double x) { return x != x; }
inline bool isinf(double x) { return x == INFINITY || x == -INFINITY; }
inline bool isfinite(double x) { return x - x == 0; }
inline bool signbit(double x) { return copysign(1.0, x) < 0; }
inline long lround(double x) { return (long)round(x); }
inline long lroundf(float x) { return (long)round(x); }
inline long lrint(double x) { return (long)rint(x); }
inline long lrintf(float x) { return (long)rint(x); }
inline long long llround(double x) { return (long long)round(x); }
inline double ldexp(double x, int e) { return x * exp2((double)e); }
inline double modf(double x, double *whole) { *whole = trunc(x); return x - *whole; }
