#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif

#include "ocrt.h"

#include <stdint.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#include <windows.h>
#include <io.h>
#include <conio.h>
#else
#include <errno.h>
#include <poll.h>
#include <termios.h>
#include <unistd.h>
#include <sys/ioctl.h>
#endif

#define OC_KEY_UP 0x100
#define OC_KEY_DOWN 0x101
#define OC_KEY_RIGHT 0x102
#define OC_KEY_LEFT 0x103
#define OC_KEY_HOME 0x104
#define OC_KEY_END 0x105
#define OC_KEY_DELETE 0x106
#define OC_KEY_PAGE_UP 0x107
#define OC_KEY_PAGE_DOWN 0x108
#define OC_KEY_INSERT 0x109
#define OC_KEY_EOF (-2)

static int oc_term_write(const char *text)
{
    fputs(text, stdout);
    fflush(stdout);
    return 1;
}

static int oc_term_writef(const char *format, ...)
{
    char buffer[256];
    va_list args;
    va_start(args, format);
    vsnprintf(buffer, sizeof(buffer), format, args);
    va_end(args);
    return oc_term_write(buffer);
}

static int oc_term_prepare(void)
{
#if defined(_WIN32)
    static int ready;
    if (!ready) {
        HANDLE handles[2];
        handles[0] = GetStdHandle(STD_OUTPUT_HANDLE);
        handles[1] = GetStdHandle(STD_ERROR_HANDLE);
        for (int i = 0; i < 2; i++) {
            DWORD mode;
            if (handles[i] != INVALID_HANDLE_VALUE && GetConsoleMode(handles[i], &mode)) {
#if defined(ENABLE_VIRTUAL_TERMINAL_PROCESSING)
                mode |= ENABLE_VIRTUAL_TERMINAL_PROCESSING;
#endif
                SetConsoleMode(handles[i], mode);
            }
        }
        ready = 1;
    }
#endif
    return 1;
}

int32_t oc_term_isatty(int32_t fd)
{
#if defined(_WIN32)
    return _isatty((int)fd) ? 1 : 0;
#else
    return isatty((int)fd) ? 1 : 0;
#endif
}

int32_t oc_term_enable_ansi(void)
{
    return oc_term_prepare();
}

int32_t oc_term_width(void)
{
#if defined(_WIN32)
    CONSOLE_SCREEN_BUFFER_INFO info;
    if (GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &info))
        return (int32_t)(info.srWindow.Right - info.srWindow.Left + 1);
    return 80;
#else
    struct winsize size;
    if (ioctl(STDOUT_FILENO, TIOCGWINSZ, &size) == 0 && size.ws_col > 0)
        return (int32_t)size.ws_col;
    return 80;
#endif
}

int32_t oc_term_height(void)
{
#if defined(_WIN32)
    CONSOLE_SCREEN_BUFFER_INFO info;
    if (GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &info))
        return (int32_t)(info.srWindow.Bottom - info.srWindow.Top + 1);
    return 24;
#else
    struct winsize size;
    if (ioctl(STDOUT_FILENO, TIOCGWINSZ, &size) == 0 && size.ws_row > 0)
        return (int32_t)size.ws_row;
    return 24;
#endif
}

int32_t oc_term_clear(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[2J\x1b[H");
}

int32_t oc_term_clear_line(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[2K\r");
}

int32_t oc_term_erase_down(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[0J");
}

int32_t oc_term_erase_up(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[1J");
}

int32_t oc_term_move_to(int32_t row, int32_t column)
{
    oc_term_prepare();
    if (row < 1)
        row = 1;
    if (column < 1)
        column = 1;
    return oc_term_writef("\x1b[%d;%dH", (int)row, (int)column);
}

int32_t oc_term_move_up(int32_t count)
{
    oc_term_prepare();
    if (count < 1)
        count = 1;
    return oc_term_writef("\x1b[%dA", (int)count);
}

int32_t oc_term_move_down(int32_t count)
{
    oc_term_prepare();
    if (count < 1)
        count = 1;
    return oc_term_writef("\x1b[%dB", (int)count);
}

int32_t oc_term_move_right(int32_t count)
{
    oc_term_prepare();
    if (count < 1)
        count = 1;
    return oc_term_writef("\x1b[%dC", (int)count);
}

int32_t oc_term_move_left(int32_t count)
{
    oc_term_prepare();
    if (count < 1)
        count = 1;
    return oc_term_writef("\x1b[%dD", (int)count);
}

int32_t oc_term_hide_cursor(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[?25l");
}

int32_t oc_term_show_cursor(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[?25h");
}

int32_t oc_term_save_cursor(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[s");
}

int32_t oc_term_restore_cursor(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[u");
}

int32_t oc_term_bell(void)
{
    oc_term_prepare();
    return oc_term_write("\x07");
}

int32_t oc_term_scroll_region(int32_t top, int32_t bottom)
{
    oc_term_prepare();
    if (top < 1)
        top = 1;
    if (bottom < top)
        bottom = top;
    return oc_term_writef("\x1b[%d;%dr", (int)top, (int)bottom);
}

int32_t oc_term_reset_scroll_region(void)
{
    oc_term_prepare();
    return oc_term_write("\x1b[r");
}

int32_t oc_term_set_title(oc_str text_s)
{
    const char *text = text_s.ptr ? text_s.ptr : "";
    if (!text)
        return 0;
#if defined(_WIN32)
    SetConsoleTitleA(text);
#endif
    oc_term_prepare();
    oc_term_write("\x1b]0;");
    oc_term_write(text);
    return oc_term_write("\x07");
}

#if defined(_WIN32)

static HANDLE oc_term_input;
static DWORD oc_term_saved_mode;
static int oc_term_raw;

int32_t oc_term_raw_mode(void)
{
    if (oc_term_raw)
        return 1;
    oc_term_input = GetStdHandle(STD_INPUT_HANDLE);
    if (oc_term_input == INVALID_HANDLE_VALUE)
        return 0;
    if (!GetConsoleMode(oc_term_input, &oc_term_saved_mode))
        return 0;
    DWORD mode = oc_term_saved_mode;
    mode &= ~(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
#if defined(ENABLE_VIRTUAL_TERMINAL_INPUT)
    mode |= ENABLE_VIRTUAL_TERMINAL_INPUT;
#endif
    if (!SetConsoleMode(oc_term_input, mode))
        return 0;
    oc_term_raw = 1;
    oc_term_prepare();
    return 1;
}

int32_t oc_term_cooked_mode(void)
{
    if (!oc_term_raw)
        return 1;
    SetConsoleMode(oc_term_input, oc_term_saved_mode);
    oc_term_raw = 0;
    return 1;
}

static int32_t oc_term_read_console(int32_t timeout_ms)
{
    DWORD start = GetTickCount();
    for (;;) {
        DWORD wait = INFINITE;
        if (timeout_ms >= 0) {
            DWORD elapsed = GetTickCount() - start;
            if (elapsed >= (DWORD)timeout_ms)
                return -1;
            wait = (DWORD)timeout_ms - elapsed;
        }
        DWORD waited = WaitForSingleObject(oc_term_input, wait);
        if (waited != WAIT_OBJECT_0)
            return -1;
        DWORD pending = 0;
        if (!GetNumberOfConsoleInputEvents(oc_term_input, &pending))
            return -1;
        while (pending > 0) {
            pending -= 1;
            INPUT_RECORD record;
            DWORD count = 0;
            if (!ReadConsoleInputW(oc_term_input, &record, 1, &count) || count == 0)
                return -1;
            if (record.EventType != KEY_EVENT)
                continue;
            if (!record.Event.KeyEvent.bKeyDown)
                continue;
            WCHAR wide = record.Event.KeyEvent.uChar.UnicodeChar;
            if (wide != 0) {
                if (wide >= 0xD800 && wide <= 0xDBFF) {
                    INPUT_RECORD next;
                    DWORD got = 0;
                    if (ReadConsoleInputW(oc_term_input, &next, 1, &got) && got &&
                        next.EventType == KEY_EVENT &&
                        next.Event.KeyEvent.uChar.UnicodeChar >= 0xDC00 &&
                        next.Event.KeyEvent.uChar.UnicodeChar <= 0xDFFF) {
                        uint32_t high = wide - 0xD800;
                        uint32_t low = next.Event.KeyEvent.uChar.UnicodeChar - 0xDC00;
                        return (int32_t)(0x10000 + (high << 10) + low);
                    }
                    return (int32_t)wide;
                }
                if (wide == 13)
                    return 10;
                if (wide == 127)
                    return 8;
                return (int32_t)wide;
            }
            switch (record.Event.KeyEvent.wVirtualKeyCode) {
            case VK_UP:
                return OC_KEY_UP;
            case VK_DOWN:
                return OC_KEY_DOWN;
            case VK_RIGHT:
                return OC_KEY_RIGHT;
            case VK_LEFT:
                return OC_KEY_LEFT;
            case VK_HOME:
                return OC_KEY_HOME;
            case VK_END:
                return OC_KEY_END;
            case VK_DELETE:
                return OC_KEY_DELETE;
            case VK_PRIOR:
                return OC_KEY_PAGE_UP;
            case VK_NEXT:
                return OC_KEY_PAGE_DOWN;
            case VK_INSERT:
                return OC_KEY_INSERT;
            case VK_ESCAPE:
                return 27;
            default:
                break;
            }
        }
        if (timeout_ms == 0)
            return -1;
    }
}

int32_t oc_term_read_key(int32_t timeout_ms)
{
    if (!oc_term_raw)
        oc_term_raw_mode();
    int32_t key = oc_term_read_console(timeout_ms);
    return key;
}

#else

static struct termios oc_term_saved;
static int oc_term_raw;

int32_t oc_term_raw_mode(void)
{
    if (oc_term_raw)
        return 1;
    if (!isatty(STDIN_FILENO))
        return 0;
    if (tcgetattr(STDIN_FILENO, &oc_term_saved) != 0)
        return 0;
    struct termios mode = oc_term_saved;
    mode.c_iflag &= ~(BRKINT | ICRNL | INPCK | ISTRIP | IXON);
    mode.c_oflag &= ~(OPOST);
    mode.c_cflag |= CS8;
    mode.c_lflag &= ~(ECHO | ICANON | IEXTEN | ISIG);
    mode.c_cc[VMIN] = 0;
    mode.c_cc[VTIME] = 0;
    if (tcsetattr(STDIN_FILENO, TCSANOW, &mode) != 0)
        return 0;
    oc_term_raw = 1;
    return 1;
}

int32_t oc_term_cooked_mode(void)
{
    if (!oc_term_raw)
        return 1;
    tcsetattr(STDIN_FILENO, TCSANOW, &oc_term_saved);
    oc_term_raw = 0;
    return 1;
}

static int32_t oc_term_read_byte(int32_t timeout_ms)
{
    struct pollfd descriptor;
    descriptor.fd = STDIN_FILENO;
    descriptor.events = POLLIN;
    descriptor.revents = 0;
    int ready = poll(&descriptor, 1, timeout_ms);
    if (ready == 0)
        return -1;
    if (ready < 0) {
        if (errno == EINTR)
            return -1;
        return -1;
    }
    unsigned char byte = 0;
    for (;;) {
        ssize_t got = read(STDIN_FILENO, &byte, 1);
        if (got == 1)
            return (int32_t)byte;
        if (got == 0)
            return OC_KEY_EOF;
        if (errno == EINTR)
            continue;
        return -1;
    }
}

static int32_t oc_term_utf8(int32_t first)
{
    uint32_t value = (uint32_t)first;
    int extra = 0;
    uint32_t minimum = 0;
    if ((first & 0xE0) == 0xC0) {
        extra = 1;
        value = (uint32_t)(first & 0x1F);
        minimum = 0x80;
    } else if ((first & 0xF0) == 0xE0) {
        extra = 2;
        value = (uint32_t)(first & 0x0F);
        minimum = 0x800;
    } else if ((first & 0xF8) == 0xF0) {
        extra = 3;
        value = (uint32_t)(first & 0x07);
        minimum = 0x10000;
    } else {
        return first;
    }
    for (int i = 0; i < extra; i++) {
        int32_t next = oc_term_read_byte(20);
        if (next < 0 || (next & 0xC0) != 0x80)
            return first;
        value = (value << 6) | (uint32_t)(next & 0x3F);
    }
    if (value < minimum || value > 0x10FFFF)
        return first;
    return (int32_t)value;
}

static int32_t oc_term_escape_sequence(void)
{
    int32_t first = oc_term_read_byte(20);
    if (first < 0)
        return 27;
    if (first != '[' && first != 'O') {
        if (first == 'P' || first == ']' || first == 'X' || first == '^' || first == '_') {
            for (;;) {
                int32_t byte = oc_term_read_byte(20);
                if (byte < 0 || byte == 7)
                    return 27;
                if (byte == 27) {
                    int32_t last = oc_term_read_byte(20);
                    if (last == '\\')
                        return 27;
                }
            }
        }
        return 27;
    }
    int32_t key = 0;
    int count = 0;
    for (;;) {
        int32_t byte = oc_term_read_byte(20);
        if (byte < 0)
            return 27;
        if (byte >= '0' && byte <= '9') {
            key = key * 10 + (byte - '0');
            count += 1;
            continue;
        }
        if (byte == ';') {
            count = 0;
            continue;
        }
        if (byte == 'A')
            return OC_KEY_UP;
        if (byte == 'B')
            return OC_KEY_DOWN;
        if (byte == 'C')
            return OC_KEY_RIGHT;
        if (byte == 'D')
            return OC_KEY_LEFT;
        if (byte == 'H')
            return OC_KEY_HOME;
        if (byte == 'F')
            return OC_KEY_END;
        if (byte == '~') {
            if (key == 1 || key == 7)
                return OC_KEY_HOME;
            if (key == 2)
                return OC_KEY_INSERT;
            if (key == 3)
                return OC_KEY_DELETE;
            if (key == 4 || key == 8)
                return OC_KEY_END;
            if (key == 5)
                return OC_KEY_PAGE_UP;
            if (key == 6)
                return OC_KEY_PAGE_DOWN;
            return 27;
        }
        (void)count;
        return 27;
    }
}

int32_t oc_term_read_key(int32_t timeout_ms)
{
    if (!oc_term_raw)
        oc_term_raw_mode();
    int32_t first = oc_term_read_byte(timeout_ms);
    if (first < 0)
        return first;
    if (first == 27)
        return oc_term_escape_sequence();
    if (first == 13)
        return 10;
    if (first == 127)
        return 8;
    if (first >= 0x80)
        return oc_term_utf8(first);
    return first;
}

#endif
