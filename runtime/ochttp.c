#include "ocrt.h"

#include <curl/curl.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct oc_http_response {
    int32_t status;
    char *body;
    size_t body_len;
    char *error;
} oc_http_response;

typedef struct oc_http_buffer {
    char *data;
    size_t len;
} oc_http_buffer;

static char *oc_http_strdup(const char *text)
{
    if (!text)
        return NULL;
    size_t n = strlen(text);
    char *out = (char *)malloc(n + 1);
    if (!out)
        return NULL;
    memcpy(out, text, n + 1);
    return out;
}

static size_t oc_http_write(char *data, size_t size, size_t count, void *user)
{
    oc_http_buffer *buffer = (oc_http_buffer *)user;
    if (!buffer)
        return 0;
    size_t amount = size * count;
    if (amount == 0)
        return 0;
    char *next = (char *)realloc(buffer->data, buffer->len + amount + 1);
    if (!next)
        return 0;
    buffer->data = next;
    memcpy(buffer->data + buffer->len, data, amount);
    buffer->len += amount;
    buffer->data[buffer->len] = '\0';
    return amount;
}

static struct curl_slist *oc_http_slist(const char *headers)
{
    if (!headers || !headers[0])
        return NULL;
    char *copy = oc_http_strdup(headers);
    if (!copy)
        return NULL;
    struct curl_slist *list = NULL;
    char *line = copy;
    while (line && *line) {
        char *next = strchr(line, '\n');
        if (next)
            *next++ = '\0';
        size_t len = strlen(line);
        if (len && line[len - 1] == '\r')
            line[len - 1] = '\0';
        if (*line)
            list = curl_slist_append(list, line);
        line = next;
    }
    free(copy);
    return list;
}

intptr_t oc_http_request(oc_str method_s, oc_str url_s, oc_str headers_s,
                         oc_str body_s, int64_t timeout_ms, int32_t follow)
{
    const char *method = method_s.ptr ? method_s.ptr : "";
    const char *url = url_s.ptr ? url_s.ptr : "";
    const char *headers = headers_s.ptr ? headers_s.ptr : "";
    const char *body = body_s.ptr ? body_s.ptr : "";
    static int global_ready;
    if (!global_ready) {
        if (curl_global_init(CURL_GLOBAL_DEFAULT) != CURLE_OK)
            return 0;
        global_ready = 1;
    }
    oc_http_response *response = (oc_http_response *)calloc(1, sizeof(*response));
    if (!response)
        return 0;
    CURL *curl = curl_easy_init();
    if (!curl) {
        response->error = oc_http_strdup("could not initialize curl");
        return (intptr_t)response;
    }
    oc_http_buffer buffer;
    buffer.data = NULL;
    buffer.len = 0;
    char error[256];
    error[0] = '\0';
    struct curl_slist *list = oc_http_slist(headers);

    const char *verb = (method && method[0]) ? method : "GET";
    curl_easy_setopt(curl, CURLOPT_URL, url ? url : "");
    curl_easy_setopt(curl, CURLOPT_CUSTOMREQUEST, verb);
    curl_easy_setopt(curl, CURLOPT_WRITEFUNCTION, oc_http_write);
    curl_easy_setopt(curl, CURLOPT_WRITEDATA, (void *)&buffer);
    curl_easy_setopt(curl, CURLOPT_NOSIGNAL, 1L);
    curl_easy_setopt(curl, CURLOPT_ACCEPT_ENCODING, "");
    curl_easy_setopt(curl, CURLOPT_USERAGENT, "ocelot/0.1");
    curl_easy_setopt(curl, CURLOPT_NOPROXY, "localhost,127.0.0.1,::1");
    curl_easy_setopt(curl, CURLOPT_ERRORBUFFER, error);
    if (list)
        curl_easy_setopt(curl, CURLOPT_HTTPHEADER, list);
    if (follow)
        curl_easy_setopt(curl, CURLOPT_FOLLOWLOCATION, 1L);
    if (timeout_ms > 0)
        curl_easy_setopt(curl, CURLOPT_TIMEOUT_MS, (long)timeout_ms);
    if (strcmp(verb, "HEAD") == 0)
        curl_easy_setopt(curl, CURLOPT_NOBODY, 1L);
    if (body_s.ptr && body_s.len) {
        curl_easy_setopt(curl, CURLOPT_POSTFIELDS, body);
        curl_easy_setopt(curl, CURLOPT_POSTFIELDSIZE, (long)body_s.len);
    }

    CURLcode result = curl_easy_perform(curl);
    if (result != CURLE_OK) {
        const char *message = error[0] ? error : curl_easy_strerror(result);
        response->error = oc_http_strdup(message);
    } else {
        long status = 0;
        curl_easy_getinfo(curl, CURLINFO_RESPONSE_CODE, &status);
        response->status = (int32_t)status;
    }
    response->body = buffer.data;
    response->body_len = buffer.len;
    if (list)
        curl_slist_free_all(list);
    curl_easy_cleanup(curl);
    return (intptr_t)response;
}

int32_t oc_http_status(intptr_t handle)
{
    oc_http_response *response = (oc_http_response *)handle;
    return response ? response->status : 0;
}

oc_str oc_http_body(intptr_t handle)
{
    oc_http_response *response = (oc_http_response *)handle;
    if (!response)
        return oc_str_new("", 0);
    return oc_str_new(response->body, response->body_len);
}

oc_str oc_http_error(intptr_t handle)
{
    oc_http_response *response = (oc_http_response *)handle;
    if (!response || !response->error)
        return oc_str_new("", 0);
    return oc_str_new(response->error, strlen(response->error));
}

void oc_http_free(intptr_t handle)
{
    oc_http_response *response = (oc_http_response *)handle;
    if (!response)
        return;
    free(response->body);
    free(response->error);
    free(response);
}
