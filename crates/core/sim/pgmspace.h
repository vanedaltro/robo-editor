// On the ESP32, constants in flash are read like any others.
#pragma once
#include <stdio.h>
#include <string.h>
#define PROGMEM
#define PGM_P const char *
#define PGM_VOID_P const void *
#define PSTR(s) (s)
#define pgm_read_byte(p) (*(const unsigned char *)(p))
#define pgm_read_word(p) (*(const unsigned short *)(p))
#define pgm_read_dword(p) (*(const unsigned int *)(p))
#define pgm_read_float(p) (*(const float *)(p))
#define pgm_read_ptr(p) (*(const void *const *)(p))
#define pgm_read_byte_near(p) pgm_read_byte(p)
#define pgm_read_word_near(p) pgm_read_word(p)
#define pgm_read_dword_near(p) pgm_read_dword(p)
#define pgm_read_float_near(p) pgm_read_float(p)
#define pgm_read_byte_far(p) pgm_read_byte(p)
#define pgm_read_word_far(p) pgm_read_word(p)
#define pgm_read_dword_far(p) pgm_read_dword(p)
#define pgm_get_far_address(p) (&(p))
#define memcpy_P memcpy
#define memcmp_P memcmp
#define strcpy_P strcpy
#define strncpy_P strncpy
#define strcat_P strcat
#define strncat_P strncat
#define strcmp_P strcmp
#define strncmp_P strncmp
#define strcasecmp_P strcasecmp
#define strlen_P strlen
#define strstr_P strstr
#define strchr_P strchr
#define sprintf_P sprintf
#define snprintf_P snprintf
#define vsnprintf_P vsnprintf
#define printf_P printf
