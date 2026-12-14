#if defined(_WIN32)
#define _CRT_RAND_S
#endif

#if !defined(_WIN32)

#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif

#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE 1
#endif

#if defined(__linux__)
#ifndef _GNU_SOURCE
#define _GNU_SOURCE 1
#endif
#endif

#if defined(__APPLE__)
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#endif

#endif

#include <stdio.h>
#include <stdlib.h>

#if defined(_WIN32) && defined(_MSC_VER)
#include <io.h>
#define isatty _isatty
#else
#include <unistd.h>
#endif
#if !defined(_WIN32)
#include <sys/resource.h>
#endif