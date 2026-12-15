#include "ocrt.h"

#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <openssl/bio.h>
#include <openssl/err.h>
#include <openssl/pem.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>

typedef struct oc_tls_session {
    SSL *ssl;
    SSL_CTX *ctx;
    int32_t last_error;
    char error[256];
} oc_tls_session;

static char oc_tls_last[256];

static void oc_tls_store_error(const char *text)
{
    if (!text)
        text = "TLS error";
    size_t length = strlen(text);
    if (length >= sizeof(oc_tls_last))
        length = sizeof(oc_tls_last) - 1;
    memcpy(oc_tls_last, text, length);
    oc_tls_last[length] = '\0';
}

static void oc_tls_capture(oc_tls_session *session)
{
    unsigned long code = ERR_get_error();
    if (code) {
        ERR_error_string_n(code, session->error, sizeof(session->error));
    } else {
        snprintf(session->error, sizeof(session->error), "TLS operation failed");
    }
    session->last_error = (int32_t)code;
    oc_tls_store_error(session->error);
}

static oc_tls_session *oc_tls_session_of(intptr_t handle)
{
    return (oc_tls_session *)handle;
}

intptr_t oc_tls_new(intptr_t fd, oc_str server_name_s, int32_t verify,
                    oc_str ca_file_s, oc_str ca_path_s)
{
    const char *server_name = server_name_s.ptr ? server_name_s.ptr : "";
    const char *ca_file = ca_file_s.ptr ? ca_file_s.ptr : "";
    const char *ca_path = ca_path_s.ptr ? ca_path_s.ptr : "";
    oc_tls_last[0] = '\0';
    if (fd < 0) {
        oc_tls_store_error("invalid socket");
        return 0;
    }
    ERR_clear_error();
#if OPENSSL_VERSION_NUMBER < 0x10100000L
    SSL_library_init();
    SSL_load_error_strings();
#endif
    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    if (!ctx) {
        oc_tls_store_error("could not create TLS context");
        return 0;
    }
    SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION);
    if (verify) {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
        int loaded = 0;
        if (ca_file && ca_file[0]) {
            if (SSL_CTX_load_verify_locations(ctx, ca_file, NULL) == 1)
                loaded = 1;
        }
        if (ca_path && ca_path[0]) {
            if (SSL_CTX_load_verify_locations(ctx, NULL, ca_path) == 1)
                loaded = 1;
        }
        if (!loaded)
            SSL_CTX_set_default_verify_paths(ctx);
    } else {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
    }
    SSL *ssl = SSL_new(ctx);
    if (!ssl) {
        SSL_CTX_free(ctx);
        oc_tls_store_error("could not create TLS session");
        return 0;
    }
    if (SSL_set_fd(ssl, (int)fd) != 1) {
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        oc_tls_store_error("could not attach TLS to socket");
        return 0;
    }
    if (server_name[0]) {
        SSL_set_tlsext_host_name(ssl, server_name);
        if (verify)
            SSL_set1_host(ssl, server_name);
    }
    if (SSL_connect(ssl) != 1) {
        unsigned long code = ERR_get_error();
        char message[256];
        if (code)
            ERR_error_string_n(code, message, sizeof(message));
        else
            snprintf(message, sizeof(message), "TLS handshake failed");
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        oc_tls_store_error(message);
        return 0;
    }
    oc_tls_session *session = (oc_tls_session *)calloc(1, sizeof(*session));
    if (!session) {
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        oc_tls_store_error("out of memory");
        return 0;
    }
    session->ssl = ssl;
    session->ctx = ctx;
    session->last_error = 0;
    session->error[0] = '\0';
    oc_tls_store_error("");
    return (intptr_t)session;
}

int64_t oc_tls_read(intptr_t handle, uint8_t *buffer, size_t capacity)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !buffer)
        return -1;
    if (capacity == 0)
        return 0;
    for (;;) {
        int amount = capacity > (size_t)INT_MAX ? INT_MAX : (int)capacity;
        ERR_clear_error();
        int got = SSL_read(session->ssl, buffer, amount);
        if (got > 0)
            return (int64_t)got;
        int error = SSL_get_error(session->ssl, got);
        if (error == SSL_ERROR_WANT_READ || error == SSL_ERROR_WANT_WRITE)
            continue;
        if (error == SSL_ERROR_ZERO_RETURN)
            return 0;
        if (error == SSL_ERROR_SYSCALL && got == 0)
            return 0;
        oc_tls_capture(session);
        return -1;
    }
}

int64_t oc_tls_write(intptr_t handle, const uint8_t *buffer, size_t capacity)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || (!buffer && capacity))
        return -1;
    size_t written = 0;
    while (written < capacity) {
        size_t remaining = capacity - written;
        int amount = remaining > (size_t)INT_MAX ? INT_MAX : (int)remaining;
        ERR_clear_error();
        int sent = SSL_write(session->ssl, buffer + written, amount);
        if (sent > 0) {
            written += (size_t)sent;
            continue;
        }
        int error = SSL_get_error(session->ssl, sent);
        if (error == SSL_ERROR_WANT_READ || error == SSL_ERROR_WANT_WRITE)
            continue;
        oc_tls_capture(session);
        return -1;
    }
    return (int64_t)written;
}

int32_t oc_tls_shutdown(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return -1;
    ERR_clear_error();
    int result = SSL_shutdown(session->ssl);
    if (result < 0) {
        oc_tls_capture(session);
        return -1;
    }
    return 0;
}

void oc_tls_free(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session)
        return;
    if (session->ssl)
        SSL_free(session->ssl);
    if (session->ctx)
        SSL_CTX_free(session->ctx);
    free(session);
}

int32_t oc_tls_verify_result(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return -1;
    return (int32_t)SSL_get_verify_result(session->ssl);
}

int32_t oc_tls_pending(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return 0;
    return (int32_t)SSL_pending(session->ssl);
}

int32_t oc_tls_session_reused(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return 0;
    return SSL_session_reused(session->ssl) ? 1 : 0;
}

oc_str oc_tls_last_error(void)
{
    return oc_str_new(oc_tls_last, strlen(oc_tls_last));
}

oc_str oc_tls_error(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session)
        return oc_tls_last_error();
    return oc_str_new(session->error, strlen(session->error));
}

oc_str oc_tls_version(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return oc_str_new("", 0);
    const char *text = SSL_get_version(session->ssl);
    return oc_str_new(text ? text : "", text ? strlen(text) : 0);
}

oc_str oc_tls_cipher(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return oc_str_new("", 0);
    const char *text = SSL_get_cipher_name(session->ssl);
    return oc_str_new(text ? text : "", text ? strlen(text) : 0);
}

static oc_str oc_tls_name(intptr_t handle, int issuer)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return oc_str_new("", 0);
    X509 *certificate = SSL_get_peer_certificate(session->ssl);
    if (!certificate)
        return oc_str_new("", 0);
    X509_NAME *name = issuer ? X509_get_issuer_name(certificate) : X509_get_subject_name(certificate);
    char buffer[1024];
    buffer[0] = '\0';
    if (name)
        X509_NAME_oneline(name, buffer, (int)sizeof(buffer));
    X509_free(certificate);
    return oc_str_new(buffer, strlen(buffer));
}

oc_str oc_tls_peer_subject(intptr_t handle)
{
    return oc_tls_name(handle, 0);
}

oc_str oc_tls_peer_issuer(intptr_t handle)
{
    return oc_tls_name(handle, 1);
}

oc_str oc_tls_peer_pem(intptr_t handle)
{
    oc_tls_session *session = oc_tls_session_of(handle);
    if (!session || !session->ssl)
        return oc_str_new("", 0);
    X509 *certificate = SSL_get_peer_certificate(session->ssl);
    if (!certificate)
        return oc_str_new("", 0);
    BIO *bio = BIO_new(BIO_s_mem());
    if (!bio) {
        X509_free(certificate);
        return oc_str_new("", 0);
    }
    PEM_write_bio_X509(bio, certificate);
    char *data = NULL;
    long length = BIO_get_mem_data(bio, &data);
    oc_str out = oc_str_new(data ? data : "", length > 0 ? (size_t)length : 0);
    BIO_free(bio);
    X509_free(certificate);
    return out;
}
