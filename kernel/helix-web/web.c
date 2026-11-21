// helix-web: Hélix's web browser (docs/ampliacion.md, J1). C, GTK 3 and the WebKitGTK 4.1 the
// desktop's kiosk runs (kernel/helix-kiosk), as a normal window of the desktop: tabs, an address
// bar, back, forward and reload, downloads to ~/Descargas, a warning page for a certificate that
// is not good, and "Sin conexión" when the network is off (R1).
//
// Nothing goes out unless the person asks (R9): no telemetry and no service of anybody else; no
// proxy discovery, no DNS prefetch, no preconnect or prefetch, no hyperlink pings, no website
// data kept from one run to the next (an ephemeral data manager) unless the person chose it,
// every permission a page asks for denied, and a search only with an engine the person chose
// (none by default). JavaScript runs without its JIT: Hélix never gives a page that is writable
// and executable at once (N4, N9, N11), and WebKit paints on the CPU.
//
// A certificate with errors is never accepted from the page: only the person decides, outside
// it, with two files of her own in ~/.config/helix-web: anchors.pem (authorities she trusts, the
// chain verified against them again, with the name and the dates) and exceptions ("HOST SHA256"
// lines: that exact certificate for that name, whatever its errors).
//
// It writes what it does, one line "helix-web: ..." each, to its output and, with HELIX_WEB_LOG,
// to that file too. HELIX_WEB_TEST=1 (the boot that compares Hélix with Linux, kernel/j1.sh):
// Skia paints in one thread, GTK neither blinks nor animates, it says where its buttons, its
// address bar and the page are in its window, and on SIGUSR1 it says "settled" once the page in
// front has painted.
#include <glib-unix.h>
#include <glib/gstdio.h>
#include <gtk/gtk.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <webkit2/webkit2.h>

#define WIDTH 1024
#define HEIGHT 680
#define DOWNLOADS "Descargas"

typedef struct {
    WebKitWebView *view;
    GtkWidget *title;  // the tab's label
    char *failed;      // the address whose load failed and whose page is ours (warning, offline)
    gboolean failing;  // the load in progress failed: its end is not a page loaded
    char *tried;       // "HOST SHA256" allowed for this tab last: never twice in a row
    char *finished;    // a page loaded whose title has not come yet: it is said with it
    char *again;       // a load cut short from under it (see on_failed), asked once more
    int retries;       // how many times in a row
    gboolean quiet;    // the next load is that one again: not said
    gboolean stopped;  // the person stopped the load (the reload button, while loading)
} Tab;

static GtkWidget *window, *notebook, *entry, *back, *forward, *reload, *security, *status;
static WebKitWebContext *context;
static WebKitSettings *settings;
static WebKitUserContentManager *content;
static GHashTable *allowed; // "HOST SHA256" -> what allowed it
static gboolean test_mode;
static FILE *log_file;
static char *geometry_said;

// --- what it says ---------------------------------------------------------------------------

static void say(const char *fmt, ...) G_GNUC_PRINTF(1, 2);
static void say(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    char *text = g_strdup_vprintf(fmt, ap);
    va_end(ap);
    printf("helix-web: %s\n", text);
    fflush(stdout);
    if (log_file) {
        fprintf(log_file, "helix-web: %s\n", text);
        fflush(log_file);
    }
    g_free(text);
}

static void set_status(const char *fmt, ...) G_GNUC_PRINTF(1, 2);
static void set_status(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    char *text = g_strdup_vprintf(fmt, ap);
    va_end(ap);
    gtk_label_set_text(GTK_LABEL(status), text);
    g_free(text);
}

// --- the person's files -----------------------------------------------------------------------

static char *config_file(const char *name) {
    return g_build_filename(g_get_user_config_dir(), "helix-web", name, NULL);
}

// The first line of one of the person's files, or NULL.
static char *first_line(const char *name) {
    char *path = config_file(name), *text = NULL;
    g_file_get_contents(path, &text, NULL, NULL);
    g_free(path);
    if (!text)
        return NULL;
    char *end = strchr(text, '\n');
    if (end)
        *end = '\0';
    g_strstrip(text);
    if (!*text) {
        g_free(text);
        return NULL;
    }
    return text;
}

// --- addresses ------------------------------------------------------------------------------

static gboolean starts_with_ci(const char *s, const char *prefix) {
    return g_ascii_strncasecmp(s, prefix, strlen(prefix)) == 0;
}

// What the person typed, as an address: NULL if it is a search and she chose no engine.
static char *typed_uri(const char *typed) {
    char *text = g_strstrip(g_strdup(typed));
    char *uri = NULL;
    if (!*text) {
        g_free(text);
        return NULL;
    }
    if (starts_with_ci(text, "http://") || starts_with_ci(text, "https://") || g_ascii_strcasecmp(text, "about:blank") == 0) {
        uri = g_strdup(text);
    } else if (!strchr(text, ' ') && (strchr(text, '.') || starts_with_ci(text, "localhost"))) {
        uri = g_strconcat("https://", text, NULL); // HTTPS unless the person says otherwise
    } else {
        char *engine = first_line("search");
        if (engine && strstr(engine, "%s")) {
            char *words = g_uri_escape_string(text, NULL, FALSE);
            char **parts = g_strsplit(engine, "%s", 2);
            uri = g_strconcat(parts[0], words, parts[1], NULL);
            g_strfreev(parts);
            g_free(words);
        }
        g_free(engine);
    }
    g_free(text);
    return uri;
}

static char *host_of(const char *uri, int *port) {
    GUri *u = g_uri_parse(uri, G_URI_FLAGS_NONE, NULL);
    if (!u)
        return NULL;
    char *host = g_strdup(g_uri_get_host(u));
    if (port) {
        *port = g_uri_get_port(u);
        if (*port < 0)
            *port = g_strcmp0(g_uri_get_scheme(u), "http") == 0 ? 80 : 443;
    }
    g_uri_unref(u);
    return host;
}

// Whether the address needs the network: http or https, and not this machine.
static gboolean outside(const char *uri) {
    if (!uri || !(starts_with_ci(uri, "http://") || starts_with_ci(uri, "https://")))
        return FALSE;
    char *host = host_of(uri, NULL);
    gboolean out = host && *host && g_ascii_strcasecmp(host, "localhost") != 0 && !g_str_has_suffix(host, ".localhost")
                   && !g_str_has_prefix(host, "127.");
    g_free(host);
    return out;
}

// Whether there is a network, as every program sees it (R1): a default route.
static gboolean network_here(void) {
    char *text = NULL;
    if (!g_file_get_contents("/proc/net/route", &text, NULL, NULL))
        return FALSE;
    gboolean found = FALSE;
    char **lines = g_strsplit(text, "\n", -1);
    for (int i = 1; lines[i] && !found; i++) {
        char **f = g_strsplit_set(g_strstrip(lines[i]), " \t", -1);
        int n = 0;
        const char *field[8] = {0};
        for (int j = 0; f[j] && n < 8; j++)
            if (*f[j])
                field[n++] = f[j];
        if (n >= 8 && strcmp(field[1], "00000000") == 0 && (strtoul(field[3], NULL, 16) & 1) && strcmp(field[7], "00000000") == 0)
            found = TRUE;
        g_strfreev(f);
    }
    g_strfreev(lines);
    g_free(text);
    return found;
}

static gboolean scheme_allowed(const char *uri) {
    static const char *schemes[] = {"http:", "https:", "about:", "data:", "blob:"};
    for (size_t i = 0; i < G_N_ELEMENTS(schemes); i++)
        if (uri && starts_with_ci(uri, schemes[i]))
            return TRUE;
    return FALSE;
}

// --- tabs -------------------------------------------------------------------------------------

static Tab *tab_of(WebKitWebView *view) {
    return g_object_get_data(G_OBJECT(view), "helix-tab");
}

static Tab *current(void) {
    int n = gtk_notebook_get_current_page(GTK_NOTEBOOK(notebook));
    if (n < 0)
        return NULL;
    return tab_of(WEBKIT_WEB_VIEW(gtk_notebook_get_nth_page(GTK_NOTEBOOK(notebook), n)));
}

static const char *title_of(Tab *t) {
    const char *title = webkit_web_view_get_title(t->view);
    return title && *title ? title : "Navegador";
}

static const char *shown_uri(Tab *t) {
    if (t->failed)
        return t->failed;
    const char *uri = webkit_web_view_get_uri(t->view);
    return uri && strcmp(uri, "about:blank") != 0 ? uri : "";
}

static void update_security(Tab *t) {
    const char *uri = shown_uri(t);
    const char *text = "";
    if (t->failed && starts_with_ci(uri, "https://")) {
        text = "";
    } else if (starts_with_ci(uri, "http://")) {
        text = "Sin cifrar";
    } else if (starts_with_ci(uri, "https://")) {
        GTlsCertificate *cert = NULL;
        GTlsCertificateFlags errors = 0;
        text = "Cifrada";
        if (webkit_web_view_get_tls_info(t->view, &cert, &errors) && errors && cert) {
            GByteArray *der = NULL;
            g_object_get(cert, "certificate", &der, NULL);
            char *print = der ? g_compute_checksum_for_data(G_CHECKSUM_SHA256, der->data, der->len) : g_strdup("");
            char *host = host_of(uri, NULL);
            char *key = g_strdup_printf("%s %s", host ? host : "", print);
            const char *why = g_hash_table_lookup(allowed, key);
            text = why && strcmp(why, "exception") == 0 ? "Excepción tuya" : why ? "Cifrada (tu autoridad)" : "";
            g_free(key);
            g_free(host);
            g_free(print);
            if (der)
                g_byte_array_unref(der);
        }
    }
    gtk_label_set_text(GTK_LABEL(security), text);
}

// The buttons, the address bar and the window's title, from the tab in front.
static void update_bar(void) {
    Tab *t = current();
    if (!t)
        return;
    gtk_widget_set_sensitive(back, webkit_web_view_can_go_back(t->view));
    gtk_widget_set_sensitive(forward, webkit_web_view_can_go_forward(t->view));
    gtk_button_set_label(GTK_BUTTON(reload), webkit_web_view_is_loading(t->view) ? "×" : "↻");
    if (!gtk_widget_has_focus(entry))
        gtk_entry_set_text(GTK_ENTRY(entry), shown_uri(t));
    gtk_window_set_title(GTK_WINDOW(window), title_of(t));
    update_security(t);
}

// --- our own pages -----------------------------------------------------------------------------

static const char *STYLE = "<style>body{font-family:sans-serif;background:#f4f5f7;color:#1d2735;margin:0}"
                           "main{max-width:640px;margin:72px auto;padding:0 24px}h1{font-size:26px;margin:0 0 16px}"
                           "p{font-size:15px;line-height:1.5}code{background:#e3e6eb;padding:2px 4px;word-break:break-all}"
                           ".warn h1{color:#b3261e}dl{font-size:14px}dt{font-weight:bold;margin-top:8px}</style>";

static const char *START =
    "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>Página en blanco</title>%s</head><body><main>"
    "<h1>Página en blanco</h1><p>Escribe una dirección arriba. Hasta que abras una, este navegador no manda nada a "
    "ninguna parte.</p><p>Lo que guarden las webs se borra al cerrarlo.</p></main></body></html>";

static void show_page(Tab *t, const char *uri, const char *html) {
    g_free(t->failed);
    t->failed = g_strdup(uri);
    webkit_web_view_load_alternate_html(t->view, html, uri, NULL);
    update_bar();
}

static void show_offline(Tab *t, const char *uri) {
    char *safe = g_markup_escape_text(uri, -1);
    char *html = g_strdup_printf(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>Sin conexión</title>%s</head><body><main>"
        "<h1>Sin conexión</h1><p>La red está apagada, así que no se ha pedido <code>%s</code> a nadie.</p>"
        "<p>Enciéndela en Ajustes › Red; lo apruebas tú con Ctrl+Alt+H. Luego, Recargar.</p></main></body></html>",
        STYLE, safe);
    say("offline: %s", uri);
    show_page(t, uri, html);
    g_free(html);
    g_free(safe);
}

static gboolean offline_later(gpointer data) {
    Tab *t = data;
    char *uri = g_object_steal_data(G_OBJECT(t->view), "helix-offline");
    if (uri)
        show_offline(t, uri);
    g_free(uri);
    return G_SOURCE_REMOVE;
}

static void open_uri(Tab *t, const char *uri) {
    g_free(t->failed);
    t->failed = NULL;
    t->retries = 0;
    t->stopped = FALSE;
    say("open: %s", uri);
    if (outside(uri) && !network_here()) {
        show_offline(t, uri);
        return;
    }
    webkit_web_view_load_uri(t->view, uri);
}

// --- certificates ---------------------------------------------------------------------------

static char *fingerprint(GTlsCertificate *cert) {
    GByteArray *der = NULL;
    g_object_get(cert, "certificate", &der, NULL);
    if (!der)
        return g_strdup("");
    char *print = g_compute_checksum_for_data(G_CHECKSUM_SHA256, der->data, der->len);
    g_byte_array_unref(der);
    return print;
}

// Whether the person's exceptions name this certificate for this name.
static gboolean excepted(const char *host, const char *print) {
    char *path = config_file("exceptions"), *text = NULL;
    gboolean found = FALSE;
    if (g_file_get_contents(path, &text, NULL, NULL)) {
        char **lines = g_strsplit(text, "\n", -1);
        for (int i = 0; lines[i] && !found; i++) {
            char **w = g_strsplit_set(g_strstrip(lines[i]), " \t", 2);
            if (w[0] && w[1] && g_ascii_strcasecmp(w[0], host) == 0) {
                GString *hex = g_string_new(NULL);
                for (const char *c = g_strstrip(w[1]); *c; c++)
                    if (*c != ':')
                        g_string_append_c(hex, g_ascii_tolower(*c));
                found = strcmp(hex->str, print) == 0;
                g_string_free(hex, TRUE);
            }
            g_strfreev(w);
        }
        g_strfreev(lines);
    }
    g_free(text);
    g_free(path);
    return found;
}

// The certificate's chain checked again against the person's own authorities, with the name and
// the dates, by the same GnuTLS: its errors. *have says whether she has any.
static GTlsCertificateFlags with_anchors(GTlsCertificate *cert, const char *host, int port, gboolean *have) {
    char *path = config_file("anchors.pem");
    *have = FALSE;
    GTlsCertificateFlags flags = G_TLS_CERTIFICATE_GENERIC_ERROR;
    if (g_file_test(path, G_FILE_TEST_IS_REGULAR)) {
        GError *error = NULL;
        GTlsDatabase *db = g_tls_file_database_new(path, &error);
        if (db) {
            *have = TRUE;
            GSocketConnectable *id = g_network_address_new(host, port);
            flags = g_tls_database_verify_chain(db, cert, G_TLS_DATABASE_PURPOSE_AUTHENTICATE_SERVER, id, NULL,
                                                G_TLS_DATABASE_VERIFY_NONE, NULL, &error);
            if (error) {
                say("tls: the person's authorities could not check it: %s", error->message);
                g_clear_error(&error);
                flags |= G_TLS_CERTIFICATE_GENERIC_ERROR;
            }
            g_object_unref(id);
            g_object_unref(db);
        } else {
            say("tls: %s: %s", path, error->message);
            g_error_free(error);
        }
    }
    g_free(path);
    return flags;
}

static char *flag_words(GTlsCertificateFlags f) {
    GString *s = g_string_new(NULL);
    static const struct {
        GTlsCertificateFlags flag;
        const char *word;
    } words[] = {{G_TLS_CERTIFICATE_UNKNOWN_CA, "unknown-ca"},     {G_TLS_CERTIFICATE_BAD_IDENTITY, "bad-identity"},
                 {G_TLS_CERTIFICATE_NOT_ACTIVATED, "not-activated"}, {G_TLS_CERTIFICATE_EXPIRED, "expired"},
                 {G_TLS_CERTIFICATE_REVOKED, "revoked"},           {G_TLS_CERTIFICATE_INSECURE, "insecure"},
                 {G_TLS_CERTIFICATE_GENERIC_ERROR, "generic"}};
    for (size_t i = 0; i < G_N_ELEMENTS(words); i++)
        if (f & words[i].flag)
            g_string_append_printf(s, "%s%s", s->len ? " " : "", words[i].word);
    return g_string_free(s, FALSE);
}

static char *date_of(GDateTime *d) {
    if (!d)
        return g_strdup("—");
    GDateTime *utc = g_date_time_to_utc(d);
    char *text = g_date_time_format(utc, "%Y-%m-%d %H:%M UTC");
    g_date_time_unref(utc);
    return text;
}

static void show_warning(Tab *t, const char *uri, const char *host, GTlsCertificate *cert, GTlsCertificateFlags errors,
                         const char *print) {
    GDateTime *from = g_tls_certificate_get_not_valid_before(cert), *to = g_tls_certificate_get_not_valid_after(cert);
    char *since = date_of(from), *until = date_of(to);
    char *subject = g_markup_escape_text(g_tls_certificate_get_subject_name(cert) ?: "—", -1);
    char *issuer = g_markup_escape_text(g_tls_certificate_get_issuer_name(cert) ?: "—", -1);
    char *safe_host = g_markup_escape_text(host, -1), *safe_uri = g_markup_escape_text(uri, -1);
    GString *why = g_string_new(NULL);
    if (errors & G_TLS_CERTIFICATE_BAD_IDENTITY)
        g_string_append_printf(why, "<li>Es de otro nombre: no es de <code>%s</code>.</li>", safe_host);
    if (errors & G_TLS_CERTIFICATE_EXPIRED)
        g_string_append_printf(why, "<li>Caducó el %s.</li>", until);
    if (errors & G_TLS_CERTIFICATE_NOT_ACTIVATED)
        g_string_append_printf(why, "<li>Aún no vale: vale desde el %s.</li>", since);
    if (errors & G_TLS_CERTIFICATE_UNKNOWN_CA)
        g_string_append(why, "<li>No lo firma ninguna autoridad que conozcas.</li>");
    if (errors & G_TLS_CERTIFICATE_REVOKED)
        g_string_append(why, "<li>Está revocado.</li>");
    if (errors & G_TLS_CERTIFICATE_INSECURE)
        g_string_append(why, "<li>Usa un algoritmo inseguro.</li>");
    if (errors & G_TLS_CERTIFICATE_GENERIC_ERROR || !why->len)
        g_string_append(why, "<li>No se ha podido comprobar.</li>");
    char *html = g_strdup_printf(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>Conexión no segura</title>%s</head>"
        "<body class=\"warn\"><main><h1>Conexión no segura</h1><p><code>%s</code> ha dado un certificado que no vale:</p>"
        "<ul>%s</ul><p>La conexión se ha cortado antes de pedirle nada: no ha recibido ni una petición ni un dato tuyo.</p>"
        "<dl><dt>Para</dt><dd>%s</dd><dt>Firmado por</dt><dd>%s</dd><dt>Vale</dt><dd>del %s al %s</dd>"
        "<dt>Huella SHA-256</dt><dd><code>%s</code></dd></dl>"
        "<p>No hay botón para seguir. Si de verdad te fías de este certificado exacto para este nombre, añade esta línea a "
        "<code>~/.config/helix-web/exceptions</code> y recarga:</p><p><code>%s %s</code></p></main></body></html>",
        STYLE, safe_uri, why->str, subject, issuer, since, until, print, safe_host, print);
    show_page(t, uri, html);
    g_free(html);
    g_string_free(why, TRUE);
    g_free(safe_uri);
    g_free(safe_host);
    g_free(issuer);
    g_free(subject);
    g_free(until);
    g_free(since);
}

static gboolean on_tls_errors(WebKitWebView *view, char *uri, GTlsCertificate *cert, GTlsCertificateFlags errors,
                              gpointer data) {
    (void)data;
    Tab *t = tab_of(view);
    int port = 443;
    char *host = host_of(uri, &port);
    char *print = fingerprint(cert);
    char *key = g_strdup_printf("%s %s", host ? host : "", print);
    const char *why = NULL;
    if (host && excepted(host, print)) {
        why = "exception";
    } else if (host) {
        gboolean have = FALSE;
        GTlsCertificateFlags mine = with_anchors(cert, host, port, &have);
        if (have && mine == 0)
            why = "anchor";
        else if (have && !(mine & G_TLS_CERTIFICATE_UNKNOWN_CA))
            errors = mine; // her authority signed it: what is still wrong with it
    }
    t->failing = TRUE;
    if (why && g_strcmp0(t->tried, key) != 0) {
        g_free(t->tried);
        t->tried = g_strdup(key);
        g_hash_table_replace(allowed, g_strdup(key), g_strdup(why));
        webkit_web_context_allow_tls_certificate_for_host(context, cert, host);
        say("tls: %s allowed by %s (%s)", host, strcmp(why, "exception") == 0 ? "an exception of the person" : "an authority of the person", print);
        webkit_web_view_load_uri(view, uri);
    } else {
        char *words = flag_words(errors);
        say("tls error: %s: %s", uri, words);
        g_free(words);
        g_free(t->tried);
        t->tried = NULL;
        show_warning(t, uri, host ? host : "", cert, errors, print);
    }
    g_free(key);
    g_free(print);
    g_free(host);
    return TRUE;
}

static gboolean load_again(gpointer data) {
    WebKitWebView *view = data;
    Tab *t = tab_of(view);
    if (gtk_notebook_page_num(GTK_NOTEBOOK(notebook), GTK_WIDGET(view)) >= 0 && t && t->again) {
        t->quiet = TRUE;
        webkit_web_view_load_uri(view, t->again);
    }
    g_object_unref(view);
    return G_SOURCE_REMOVE;
}

static gboolean on_failed(WebKitWebView *view, WebKitLoadEvent event, char *uri, GError *error, gpointer data) {
    (void)event, (void)data;
    Tab *t = tab_of(view);
    // Whatever the failure, no page was loaded (a download, a load stopped or replaced).
    t->failing = TRUE;
    // GIO's own "cancelled", not WebKit's: nobody here stopped it. WebKit opens a connection ahead
    // while it decides on a navigation, and when that one's certificate is refused (the TLS
    // handshake already cut, no HTTP sent), the load that was waiting for it may be cancelled
    // instead of being told why (seen once, on Linux, for the certificate of another name). The
    // load is asked again, at most twice, so that its own connection says it.
    if (g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED) && !t->stopped && t->retries < 2 && outside(uri)) {
        t->retries++;
        g_free(t->again);
        t->again = g_strdup(uri);
        fprintf(stderr, "helix-web: %s was cut short (%s): once more\n", uri, error->message);
        g_timeout_add(500, load_again, g_object_ref(view));
        return TRUE;
    }
    if (g_error_matches(error, WEBKIT_NETWORK_ERROR, WEBKIT_NETWORK_ERROR_CANCELLED)
        || g_error_matches(error, WEBKIT_POLICY_ERROR, WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE)
        || g_error_matches(error, WEBKIT_PLUGIN_ERROR, WEBKIT_PLUGIN_ERROR_WILL_HANDLE_LOAD))
        return FALSE;
    if (outside(uri) && !network_here()) {
        show_offline(t, uri);
        return TRUE;
    }
    say("failed: %s: %s", uri, error->message);
    char *safe = g_markup_escape_text(uri, -1), *message = g_markup_escape_text(error->message, -1);
    char *html = g_strdup_printf(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>No se pudo abrir</title>%s</head><body><main>"
        "<h1>No se pudo abrir la página</h1><p><code>%s</code></p><p>%s</p></main></body></html>",
        STYLE, safe, message);
    show_page(t, uri, html);
    g_free(html);
    g_free(message);
    g_free(safe);
    return TRUE;
}

// --- what the pages do ----------------------------------------------------------------------

// A page loaded, with its title: WebKit gives the title after the load ends, so a page is said
// when both are there (or, without a title, when the next load starts).
static void say_loaded(Tab *t) {
    if (!t->finished)
        return;
    say("loaded: %s | %s", t->finished, title_of(t));
    g_free(t->finished);
    t->finished = NULL;
}

static void on_load(WebKitWebView *view, WebKitLoadEvent event, gpointer data) {
    (void)data;
    Tab *t = tab_of(view);
    if (event == WEBKIT_LOAD_STARTED) {
        say_loaded(t);
        t->failing = FALSE;
        if (!t->quiet)
            say("loading: %s", webkit_web_view_get_uri(view));
        t->quiet = FALSE;
    } else if (event == WEBKIT_LOAD_COMMITTED) {
        const char *uri = webkit_web_view_get_uri(view);
        if (!t->failed || g_strcmp0(uri, t->failed) != 0) {
            g_free(t->failed);
            t->failed = NULL;
        }
    } else if (event == WEBKIT_LOAD_FINISHED) {
        if (!t->failing) {
            g_free(t->finished);
            t->finished = g_strdup(webkit_web_view_get_uri(view));
            const char *title = webkit_web_view_get_title(view);
            if (title && *title)
                say_loaded(t);
        }
        if (t->failing && !t->failed)
            t->failing = FALSE;
        if (!t->failed) {
            g_free(t->tried);
            t->tried = NULL;
        }
        if (!t->failing)
            t->retries = 0;
        if (!g_object_get_data(G_OBJECT(window), "helix-ready")) {
            g_object_set_data(G_OBJECT(window), "helix-ready", GINT_TO_POINTER(1));
            say("ready");
        }
    }
    if (t == current())
        update_bar();
}

static void on_title(WebKitWebView *view, GParamSpec *spec, gpointer data) {
    (void)spec, (void)data;
    Tab *t = tab_of(view);
    const char *title = webkit_web_view_get_title(view);
    gtk_label_set_text(GTK_LABEL(t->title), title_of(t));
    if (t == current())
        gtk_window_set_title(GTK_WINDOW(window), title_of(t));
    if (title && *title) {
        if (t == current())
            say("title: %s", title);
        say_loaded(t);
    }
}

static void on_uri(WebKitWebView *view, GParamSpec *spec, gpointer data) {
    (void)spec, (void)data;
    if (tab_of(view) == current())
        update_bar();
}

static gboolean on_decide(WebKitWebView *view, WebKitPolicyDecision *decision, WebKitPolicyDecisionType kind,
                          gpointer data) {
    (void)data;
    if (kind == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
        WebKitResponsePolicyDecision *r = WEBKIT_RESPONSE_POLICY_DECISION(decision);
        WebKitURIResponse *response = webkit_response_policy_decision_get_response(r);
        SoupMessageHeaders *headers = webkit_uri_response_get_http_headers(response);
        const char *how = headers ? soup_message_headers_get_one(headers, "Content-Disposition") : NULL;
        while (how && (*how == ' ' || *how == '\t'))
            how++;
        gboolean attachment = how && starts_with_ci(how, "attachment");
        if (webkit_response_policy_decision_is_main_frame_main_resource(r)
            && (attachment || !webkit_response_policy_decision_is_mime_type_supported(r))) {
            webkit_policy_decision_download(decision);
            return TRUE;
        }
        return FALSE;
    }
    WebKitNavigationAction *action =
        webkit_navigation_policy_decision_get_navigation_action(WEBKIT_NAVIGATION_POLICY_DECISION(decision));
    const char *uri = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
    if (!scheme_allowed(uri)) {
        say("refused: %s", uri);
        set_status("No se abre: %s", uri);
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    if (kind == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION && outside(uri) && !network_here()) {
        // Not even the DNS is asked: the page that says so, once this decision is done.
        webkit_policy_decision_ignore(decision);
        g_object_set_data_full(G_OBJECT(view), "helix-offline", g_strdup(uri), g_free);
        g_idle_add(offline_later, tab_of(view));
        return TRUE;
    }
    return FALSE;
}

static const char *asked_for(WebKitPermissionRequest *r, const char **english) {
    static const struct {
        GType (*type)(void);
        const char *en, *es;
    } kinds[] = {
        {webkit_geolocation_permission_request_get_type, "the location", "tu ubicación"},
        {webkit_notification_permission_request_get_type, "notifications", "mandarte avisos"},
        {webkit_user_media_permission_request_get_type, "the camera or the microphone", "la cámara o el micrófono"},
        {webkit_clipboard_permission_request_get_type, "the clipboard", "el portapapeles"},
        {webkit_pointer_lock_permission_request_get_type, "the pointer", "quedarse con el puntero"},
        {webkit_device_info_permission_request_get_type, "the devices", "ver tus dispositivos"},
        {webkit_media_key_system_permission_request_get_type, "encrypted media", "contenido cifrado"},
        {webkit_install_missing_media_plugins_permission_request_get_type, "media plugins", "instalar códecs"},
        {webkit_website_data_access_permission_request_get_type, "its data on another site", "sus datos en otra web"},
    };
    for (size_t i = 0; i < G_N_ELEMENTS(kinds); i++)
        if (G_TYPE_CHECK_INSTANCE_TYPE(r, kinds[i].type())) {
            *english = kinds[i].en;
            return kinds[i].es;
        }
    *english = "a permission";
    return "un permiso";
}

static gboolean on_permission(WebKitWebView *view, WebKitPermissionRequest *request, gpointer data) {
    (void)data;
    const char *english = NULL;
    const char *what = asked_for(request, &english);
    char *host = host_of(webkit_web_view_get_uri(view) ?: "", NULL);
    webkit_permission_request_deny(request);
    say("denied: %s asked for %s", host ? host : "the page", english);
    set_status("Denegado: %s pidió %s.", host ? host : "la página", what);
    g_free(host);
    return TRUE;
}

static gboolean on_query_permission(WebKitWebView *view, WebKitPermissionStateQuery *query, gpointer data) {
    (void)view, (void)data;
    webkit_permission_state_query_finish(query, WEBKIT_PERMISSION_STATE_DENIED);
    return TRUE;
}

static void on_target(WebKitWebView *view, WebKitHitTestResult *hit, guint modifiers, gpointer data) {
    (void)modifiers, (void)data;
    if (tab_of(view) != current())
        return;
    if (webkit_hit_test_result_context_is_link(hit))
        set_status("%s", webkit_hit_test_result_get_link_uri(hit));
    else
        set_status("%s", "");
}

static gboolean no_fullscreen(WebKitWebView *view, gpointer data) {
    (void)view, (void)data;
    return TRUE;
}

static void on_terminated(WebKitWebView *view, WebKitWebProcessTerminationReason reason, gpointer data) {
    (void)data;
    say("the web process of a tab ended (%s)", reason == WEBKIT_WEB_PROCESS_CRASHED ? "crashed" : "out of memory or ended");
    if (tab_of(view) == current())
        set_status("La página se cerró de golpe: Recargar la abre otra vez.");
}

// --- downloads --------------------------------------------------------------------------------

static char *clean_name(const char *suggested) {
    char *base = g_path_get_basename(suggested && *suggested ? suggested : "descarga");
    for (char *c = base; *c; c++)
        if (*c == '/' || *c == '\\' || (unsigned char)*c < 0x20)
            *c = '_';
    while (*base == '.')
        memmove(base, base + 1, strlen(base));
    if (!*base) {
        g_free(base);
        base = g_strdup("descarga");
    }
    return base;
}

static gboolean on_destination(WebKitDownload *download, char *suggested, gpointer data) {
    (void)data;
    char *dir = g_build_filename(g_get_home_dir(), DOWNLOADS, NULL);
    g_mkdir_with_parents(dir, 0700);
    char *name = clean_name(suggested);
    char *path = g_build_filename(dir, name, NULL);
    for (int n = 2; g_file_test(path, G_FILE_TEST_EXISTS) && n < 1000; n++) {
        const char *dot = strrchr(name, '.');
        size_t stem = dot && dot != name ? (size_t)(dot - name) : strlen(name);
        char *other = g_strdup_printf("%.*s (%d)%s", (int)stem, name, n, name + stem);
        g_free(path);
        path = g_build_filename(dir, other, NULL);
        g_free(other);
    }
    char *uri = g_filename_to_uri(path, NULL, NULL);
    webkit_download_set_allow_overwrite(download, FALSE);
    webkit_download_set_destination(download, uri);
    g_object_set_data_full(G_OBJECT(download), "helix-path", g_strdup(path), g_free);
    say("download started: %s", path);
    char *shown = g_path_get_basename(path);
    set_status("Descargando en Descargas: %s", shown);
    g_free(shown);
    g_free(uri);
    g_free(path);
    g_free(name);
    g_free(dir);
    return TRUE;
}

static void on_downloaded(WebKitDownload *download, gpointer data) {
    (void)data;
    const char *path = g_object_get_data(G_OBJECT(download), "helix-path");
    if (g_object_get_data(G_OBJECT(download), "helix-failed"))
        return;
    char *name = g_path_get_basename(path ? path : "");
    say("download finished: %s", path ? path : "?");
    set_status("Descargado en Descargas: %s", name);
    g_free(name);
}

static void on_download_failed(WebKitDownload *download, GError *error, gpointer data) {
    (void)data;
    g_object_set_data(G_OBJECT(download), "helix-failed", GINT_TO_POINTER(1));
    say("download failed: %s", error->message);
    set_status("No se pudo descargar: %s", error->message);
}

static void on_download(WebKitWebContext *ctx, WebKitDownload *download, gpointer data) {
    (void)ctx, (void)data;
    g_signal_connect(download, "decide-destination", G_CALLBACK(on_destination), NULL);
    g_signal_connect(download, "finished", G_CALLBACK(on_downloaded), NULL);
    g_signal_connect(download, "failed", G_CALLBACK(on_download_failed), NULL);
}

// --- making tabs ------------------------------------------------------------------------------

static Tab *new_tab(WebKitWebView *related, gboolean front);

static void close_tab(Tab *t) {
    int n = gtk_notebook_page_num(GTK_NOTEBOOK(notebook), GTK_WIDGET(t->view));
    if (n < 0)
        return;
    gtk_notebook_remove_page(GTK_NOTEBOOK(notebook), n);
    if (gtk_notebook_get_n_pages(GTK_NOTEBOOK(notebook)) == 0)
        gtk_widget_destroy(window);
}

static void on_close_clicked(GtkButton *button, gpointer data) {
    (void)button;
    close_tab(tab_of(WEBKIT_WEB_VIEW(data)));
}

static void on_close_asked(WebKitWebView *view, gpointer data) {
    (void)data;
    close_tab(tab_of(view));
}

static GtkWidget *on_create(WebKitWebView *view, WebKitNavigationAction *action, gpointer data) {
    (void)action, (void)data;
    return GTK_WIDGET(new_tab(view, TRUE)->view);
}

static void on_ready_to_show(WebKitWebView *view, gpointer data) {
    (void)data;
    gtk_widget_show(GTK_WIDGET(view));
}

static void free_tab(gpointer data) {
    Tab *t = data;
    g_free(t->failed);
    g_free(t->tried);
    g_free(t->finished);
    g_free(t->again);
    g_free(t);
}

static Tab *new_tab(WebKitWebView *related, gboolean front) {
    Tab *t = g_new0(Tab, 1);
    if (related)
        t->view = WEBKIT_WEB_VIEW(g_object_new(WEBKIT_TYPE_WEB_VIEW, "related-view", related, "settings", settings,
                                               "user-content-manager", content, NULL));
    else
        t->view = WEBKIT_WEB_VIEW(g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, "settings", settings,
                                               "user-content-manager", content, NULL));
    g_object_set_data_full(G_OBJECT(t->view), "helix-tab", t, free_tab);
    g_signal_connect(t->view, "load-changed", G_CALLBACK(on_load), NULL);
    g_signal_connect(t->view, "load-failed", G_CALLBACK(on_failed), NULL);
    g_signal_connect(t->view, "load-failed-with-tls-errors", G_CALLBACK(on_tls_errors), NULL);
    g_signal_connect(t->view, "notify::title", G_CALLBACK(on_title), NULL);
    g_signal_connect(t->view, "notify::uri", G_CALLBACK(on_uri), NULL);
    g_signal_connect(t->view, "notify::is-loading", G_CALLBACK(on_uri), NULL);
    g_signal_connect(t->view, "decide-policy", G_CALLBACK(on_decide), NULL);
    g_signal_connect(t->view, "permission-request", G_CALLBACK(on_permission), NULL);
    g_signal_connect(t->view, "query-permission-state", G_CALLBACK(on_query_permission), NULL);
    g_signal_connect(t->view, "mouse-target-changed", G_CALLBACK(on_target), NULL);
    g_signal_connect(t->view, "enter-fullscreen", G_CALLBACK(no_fullscreen), NULL);
    g_signal_connect(t->view, "web-process-terminated", G_CALLBACK(on_terminated), NULL);
    g_signal_connect(t->view, "create", G_CALLBACK(on_create), NULL);
    g_signal_connect(t->view, "ready-to-show", G_CALLBACK(on_ready_to_show), NULL);
    g_signal_connect(t->view, "close", G_CALLBACK(on_close_asked), NULL);

    GtkWidget *label = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 4);
    t->title = gtk_label_new("Navegador");
    gtk_label_set_ellipsize(GTK_LABEL(t->title), PANGO_ELLIPSIZE_END);
    gtk_label_set_width_chars(GTK_LABEL(t->title), 18);
    gtk_label_set_max_width_chars(GTK_LABEL(t->title), 18);
    gtk_label_set_xalign(GTK_LABEL(t->title), 0);
    GtkWidget *close = gtk_button_new_with_label("×");
    gtk_button_set_relief(GTK_BUTTON(close), GTK_RELIEF_NONE);
    gtk_widget_set_can_focus(close, FALSE);
    g_signal_connect(close, "clicked", G_CALLBACK(on_close_clicked), t->view);
    gtk_box_pack_start(GTK_BOX(label), t->title, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(label), close, FALSE, FALSE, 0);
    gtk_widget_show_all(label);

    int n = gtk_notebook_append_page(GTK_NOTEBOOK(notebook), GTK_WIDGET(t->view), label);
    gtk_notebook_set_tab_reorderable(GTK_NOTEBOOK(notebook), GTK_WIDGET(t->view), TRUE);
    if (!related)
        gtk_widget_show(GTK_WIDGET(t->view));
    if (front)
        gtk_notebook_set_current_page(GTK_NOTEBOOK(notebook), n);
    return t;
}

static void start_page(Tab *t) {
    char *html = g_strdup_printf(START, STYLE);
    g_free(t->failed);
    t->failed = NULL;
    webkit_web_view_load_html(t->view, html, "about:blank");
    g_free(html);
}

// --- the bar ----------------------------------------------------------------------------------

static void go(const char *typed) {
    Tab *t = current();
    if (!t)
        return;
    char *uri = typed_uri(typed);
    if (!uri) {
        say("no search engine for: %s", typed);
        set_status("%s", "No hay buscador: escribe una dirección (o elige uno en ~/.config/helix-web/search).");
        return;
    }
    open_uri(t, uri);
    gtk_widget_grab_focus(GTK_WIDGET(t->view));
    g_free(uri);
}

static void on_activate(GtkEntry *e, gpointer data) {
    (void)data;
    go(gtk_entry_get_text(e));
}

static void on_back(GtkButton *b, gpointer data) {
    (void)b, (void)data;
    Tab *t = current();
    if (t && webkit_web_view_can_go_back(t->view))
        webkit_web_view_go_back(t->view);
}

static void on_forward(GtkButton *b, gpointer data) {
    (void)b, (void)data;
    Tab *t = current();
    if (t && webkit_web_view_can_go_forward(t->view))
        webkit_web_view_go_forward(t->view);
}

static void do_reload(void) {
    Tab *t = current();
    if (!t)
        return;
    if (webkit_web_view_is_loading(t->view)) {
        t->stopped = TRUE;
        webkit_web_view_stop_loading(t->view);
    } else if (t->failed) {
        char *uri = g_strdup(t->failed);
        open_uri(t, uri);
        g_free(uri);
    } else {
        webkit_web_view_reload(t->view);
    }
}

static void on_reload(GtkButton *b, gpointer data) {
    (void)b, (void)data;
    do_reload();
}

static void on_new_tab(GtkButton *b, gpointer data) {
    (void)b, (void)data;
    start_page(new_tab(NULL, TRUE));
    gtk_widget_grab_focus(entry);
}

static gboolean update_bar_later(gpointer data) {
    (void)data;
    update_bar();
    return G_SOURCE_REMOVE;
}

static void on_switch(GtkNotebook *nb, GtkWidget *page, guint n, gpointer data) {
    (void)nb, (void)n, (void)data;
    gtk_entry_set_text(GTK_ENTRY(entry), shown_uri(tab_of(WEBKIT_WEB_VIEW(page))));
    g_idle_add(update_bar_later, NULL);
}

static gboolean on_key(GtkWidget *w, GdkEventKey *e, gpointer data) {
    (void)w, (void)data;
    guint mods = e->state & gtk_accelerator_get_default_mod_mask();
    guint key = gdk_keyval_to_lower(e->keyval);
    Tab *t = current();
    if (mods == GDK_CONTROL_MASK && key == GDK_KEY_l) {
        gtk_widget_grab_focus(entry);
        gtk_editable_select_region(GTK_EDITABLE(entry), 0, -1);
        return TRUE;
    }
    if (mods == GDK_CONTROL_MASK && key == GDK_KEY_t) {
        on_new_tab(NULL, NULL);
        return TRUE;
    }
    if (mods == GDK_CONTROL_MASK && key == GDK_KEY_w && t) {
        close_tab(t);
        return TRUE;
    }
    if ((mods == GDK_CONTROL_MASK && key == GDK_KEY_r) || (mods == 0 && e->keyval == GDK_KEY_F5)) {
        do_reload();
        return TRUE;
    }
    if (mods == GDK_MOD1_MASK && (e->keyval == GDK_KEY_Left || e->keyval == GDK_KEY_Right)) {
        e->keyval == GDK_KEY_Left ? on_back(NULL, NULL) : on_forward(NULL, NULL);
        return TRUE;
    }
    if ((mods & GDK_CONTROL_MASK) && (e->keyval == GDK_KEY_Tab || e->keyval == GDK_KEY_ISO_Left_Tab)) {
        int n = gtk_notebook_get_n_pages(GTK_NOTEBOOK(notebook));
        int at = gtk_notebook_get_current_page(GTK_NOTEBOOK(notebook));
        int step = (mods & GDK_SHIFT_MASK) || e->keyval == GDK_KEY_ISO_Left_Tab ? n - 1 : 1;
        gtk_notebook_set_current_page(GTK_NOTEBOOK(notebook), (at + step) % n);
        return TRUE;
    }
    if (mods == 0 && e->keyval == GDK_KEY_Escape && gtk_widget_has_focus(entry) && t) {
        gtk_entry_set_text(GTK_ENTRY(entry), shown_uri(t));
        gtk_widget_grab_focus(GTK_WIDGET(t->view));
        return TRUE;
    }
    return FALSE;
}

// --- the test mode ----------------------------------------------------------------------------

// Where a widget is in the window: x,y wxh.
static char *place_of(GtkWidget *w) {
    int x = 0, y = 0;
    GtkAllocation a;
    gtk_widget_get_allocation(w, &a);
    gtk_widget_translate_coordinates(w, window, 0, 0, &x, &y);
    return g_strdup_printf("%d,%d %dx%d", x, y, a.width, a.height);
}

static void say_geometry(void) {
    Tab *t = current();
    if (!test_mode || !t || !gtk_widget_get_mapped(GTK_WIDGET(t->view)))
        return;
    char *b = place_of(back), *f = place_of(forward), *r = place_of(reload), *e = place_of(entry),
         *v = place_of(GTK_WIDGET(t->view));
    char *line = g_strdup_printf("back %s; forward %s; reload %s; entry %s; view %s", b, f, r, e, v);
    if (g_strcmp0(line, geometry_said) != 0) {
        say("geometry: %s", line);
        g_free(geometry_said);
        geometry_said = line;
    } else {
        g_free(line);
    }
    g_free(b), g_free(f), g_free(r), g_free(e), g_free(v);
}

static gboolean geometry_later(gpointer data) {
    (void)data;
    say_geometry();
    return G_SOURCE_REMOVE;
}

static void on_allocate(GtkWidget *w, GdkRectangle *a, gpointer data) {
    (void)w, (void)a, (void)data;
    g_idle_add(geometry_later, NULL);
}

static const char *SETTLE = "await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));\n"
                            "return document.title;\n";

static void settled(GObject *view, GAsyncResult *result, gpointer data) {
    (void)data;
    GError *error = NULL;
    JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(view), result, &error);
    say_geometry();
    if (value) {
        char *title = jsc_value_to_string(value);
        say("settled: %s", title);
        g_free(title);
        g_object_unref(value);
    } else {
        say("settled, without the page: %s", error->message);
        g_error_free(error);
    }
}

static gboolean settle(gpointer data) {
    (void)data;
    Tab *t = current();
    if (t)
        webkit_web_view_call_async_javascript_function(t->view, SETTLE, -1, NULL, NULL, NULL, NULL, settled, NULL);
    return G_SOURCE_CONTINUE;
}

static gboolean quit(gpointer data) {
    (void)data;
    say("asked to end");
    gtk_main_quit();
    return G_SOURCE_REMOVE;
}

static void on_destroy(GtkWidget *w, gpointer data) {
    (void)w, (void)data;
    say("window closed");
    gtk_main_quit();
}

// --- the context: nothing kept, nothing speculative --------------------------------------------

static WebKitWebContext *make_context(void) {
    char *keep = config_file("keep");
    gboolean keeps = g_file_test(keep, G_FILE_TEST_EXISTS);
    g_free(keep);
    WebKitWebsiteDataManager *data;
    char *cookies = NULL;
    if (keeps) {
        char *d = g_build_filename(g_get_user_data_dir(), "helix-web", NULL);
        char *c = g_build_filename(g_get_user_cache_dir(), "helix-web", NULL);
        data = webkit_website_data_manager_new("base-data-directory", d, "base-cache-directory", c, NULL);
        cookies = g_build_filename(d, "cookies.sqlite", NULL);
        g_free(c);
        g_free(d);
    } else {
        data = webkit_website_data_manager_new_ephemeral();
    }
    // No proxy, so nobody looks for one (WPAD would ask the DNS unasked).
    webkit_website_data_manager_set_network_proxy_settings(data, WEBKIT_NETWORK_PROXY_MODE_NO_PROXY, NULL);
    webkit_website_data_manager_set_tls_errors_policy(data, WEBKIT_TLS_ERRORS_POLICY_FAIL);
    WebKitWebContext *ctx = webkit_web_context_new_with_website_data_manager(data);
    WebKitCookieManager *jar = webkit_website_data_manager_get_cookie_manager(data);
    webkit_cookie_manager_set_accept_policy(jar, WEBKIT_COOKIE_POLICY_ACCEPT_NO_THIRD_PARTY);
    if (cookies)
        webkit_cookie_manager_set_persistent_storage(jar, cookies, WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE);
    g_object_unref(data);
    webkit_web_context_set_cache_model(ctx, WEBKIT_CACHE_MODEL_WEB_BROWSER);
    webkit_web_context_set_spell_checking_enabled(ctx, FALSE);
    const char *languages[] = {"es-ES", "es", "en", NULL};
    webkit_web_context_set_preferred_languages(ctx, languages);
    g_signal_connect(ctx, "download-started", G_CALLBACK(on_download), NULL);
    say("website data: %s", keeps ? "kept (~/.config/helix-web/keep)" : "not kept");
    g_free(cookies);
    return ctx;
}

static WebKitSettings *make_settings(void) {
    WebKitSettings *s = webkit_settings_new();
    // A deprecated one is set by name, so that the build has no warnings. (Not
    // enable-hyperlink-auditing: in 2.52 it does nothing, and block_pings does it.)
    g_object_set(s, "enable-javascript", TRUE, "enable-developer-extras", FALSE, "enable-dns-prefetching", FALSE,
                 "enable-webrtc", FALSE, "enable-media-stream", FALSE,
                 "enable-media", FALSE, "enable-mediasource", FALSE, "enable-media-capabilities", FALSE,
                 "enable-encrypted-media", FALSE, "enable-webaudio", FALSE, "enable-webgl", FALSE,
                 "enable-2d-canvas-acceleration", FALSE, "hardware-acceleration-policy",
                 WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER, "javascript-can-open-windows-automatically", FALSE,
                 "javascript-can-access-clipboard", FALSE, "allow-file-access-from-file-urls", FALSE,
                 "allow-universal-access-from-file-urls", FALSE, "allow-top-navigation-to-data-urls", FALSE,
                 "enable-back-forward-navigation-gestures", FALSE, NULL);
    if (test_mode)
        g_object_set(s, "enable-smooth-scrolling", FALSE, NULL);
    static const char *off[] = {"LinkDNSPrefetch",          "LinkPreconnect", "LinkPreconnectEarlyHints",
                                "SpeculationRulesPrefetch", "LinkPrefetch",   "PrivateClickMeasurement"};
    WebKitFeatureList *features = webkit_settings_get_all_features();
    GString *done = g_string_new(NULL);
    for (gsize i = 0; i < webkit_feature_list_get_length(features); i++) {
        WebKitFeature *f = webkit_feature_list_get(features, i);
        for (size_t j = 0; j < G_N_ELEMENTS(off); j++)
            if (g_strcmp0(webkit_feature_get_identifier(f), off[j]) == 0) {
                webkit_settings_set_feature_enabled(s, f, FALSE);
                g_string_append_printf(done, "%s%s", done->len ? " " : "", off[j]);
            }
    }
    webkit_feature_list_unref(features);
    say("off: %s, DNS prefetch, WebRTC, media, WebGL", done->str);
    g_string_free(done, TRUE);
    return s;
}

// WebKitGTK 2.52 always sends a link's pings (<a ping>: "enable-hyperlink-auditing is deprecated
// and does nothing"), and beacons (navigator.sendBeacon) go the same way: a content rule blocks
// every load of the kind "ping", before it leaves. Compiled once at the start, into the runtime
// folder; without it the browser does not run (R9).
static const char *NO_PINGS = "[{\"trigger\":{\"url-filter\":\".*\",\"resource-type\":[\"ping\"]},"
                              "\"action\":{\"type\":\"block\"}}]";

typedef struct {
    gboolean done;
    WebKitUserContentFilter *filter;
    char *why;
} Compiled;

static void compiled(GObject *store, GAsyncResult *result, gpointer data) {
    Compiled *c = data;
    GError *error = NULL;
    c->filter = webkit_user_content_filter_store_save_finish(WEBKIT_USER_CONTENT_FILTER_STORE(store), result, &error);
    if (!c->filter) {
        c->why = g_strdup(error->message);
        g_error_free(error);
    }
    c->done = TRUE;
}

static gboolean block_pings(void) {
    char *dir = g_build_filename(g_get_user_runtime_dir(), "helix-web", NULL);
    g_mkdir_with_parents(dir, 0700);
    WebKitUserContentFilterStore *store = webkit_user_content_filter_store_new(dir);
    GBytes *rules = g_bytes_new_static(NO_PINGS, strlen(NO_PINGS));
    Compiled c = {0};
    webkit_user_content_filter_store_save(store, "no-pings", rules, NULL, compiled, &c);
    while (!c.done)
        g_main_context_iteration(NULL, TRUE);
    gboolean ok = c.filter != NULL;
    if (ok) {
        webkit_user_content_manager_add_filter(content, c.filter);
        webkit_user_content_filter_unref(c.filter);
        say("pings and beacons blocked (a content rule, in %s)", dir);
    } else {
        say("the rule that blocks pings could not be made (%s): not running", c.why);
    }
    g_free(c.why);
    g_bytes_unref(rules);
    g_object_unref(store);
    g_free(dir);
    return ok;
}

// What Hélix's rules ask of WebKit (docs/nucleo.md, N13), whatever the environment says: no JIT,
// and painting on the CPU, without LLVM.
static void hold_to_the_rules(void) {
    g_setenv("JSC_useJIT", "0", TRUE);
    g_setenv("WEBKIT_DISABLE_DMABUF_RENDERER", "1", TRUE);
    g_setenv("WEBKIT_DISABLE_COMPOSITING_MODE", "1", TRUE);
    g_setenv("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1", TRUE);
    g_setenv("GALLIUM_DRIVER", "softpipe", TRUE);
    g_setenv("DRAW_USE_LLVM", "0", TRUE);
    // No media (enable-media is off): GStreamer has nothing to scan.
    g_setenv("GST_PLUGIN_SYSTEM_PATH_1_0", "/nonexistent", FALSE);
    if (test_mode)
        g_setenv("WEBKIT_SKIA_CPU_PAINTING_THREADS", "0", TRUE);
}

static GtkWidget *bar_button(const char *text, GCallback clicked) {
    GtkWidget *b = gtk_button_new_with_label(text);
    gtk_widget_set_can_focus(b, FALSE);
    gtk_widget_set_size_request(b, 40, -1);
    g_signal_connect(b, "clicked", clicked, NULL);
    return b;
}

int main(int argc, char **argv) {
    // J1: GTK gives the program's name to the window as its app_id: helix-display and serve.py
    // know the browser by it (its .desktop is helix-web.desktop).
    g_set_prgname("helix-web");
    test_mode = g_strcmp0(g_getenv("HELIX_WEB_TEST"), "1") == 0;
    const char *log_path = g_getenv("HELIX_WEB_LOG");
    if (log_path && *log_path)
        log_file = fopen(log_path, "a");
    hold_to_the_rules();
    gtk_init(&argc, &argv);
    if (test_mode)
        g_object_set(gtk_settings_get_default(), "gtk-cursor-blink", FALSE, "gtk-enable-animations", FALSE, NULL);
    allowed = g_hash_table_new_full(g_str_hash, g_str_equal, g_free, g_free);
    context = make_context();
    settings = make_settings();
    content = webkit_user_content_manager_new();
    if (!block_pings())
        return 1;

    window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window), "Navegador");
    gtk_window_set_default_size(GTK_WINDOW(window), WIDTH, HEIGHT);
    g_signal_connect(window, "destroy", G_CALLBACK(on_destroy), NULL);
    g_signal_connect(window, "key-press-event", G_CALLBACK(on_key), NULL);

    GtkWidget *bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 4);
    gtk_container_set_border_width(GTK_CONTAINER(bar), 4);
    back = bar_button("←", G_CALLBACK(on_back));
    forward = bar_button("→", G_CALLBACK(on_forward));
    reload = bar_button("↻", G_CALLBACK(on_reload));
    entry = gtk_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(entry), "Escribe una dirección");
    gtk_entry_set_input_purpose(GTK_ENTRY(entry), GTK_INPUT_PURPOSE_URL);
    g_signal_connect(entry, "activate", G_CALLBACK(on_activate), NULL);
    security = gtk_label_new("");
    gtk_label_set_width_chars(GTK_LABEL(security), 22);
    gtk_label_set_xalign(GTK_LABEL(security), 0);
    gtk_box_pack_start(GTK_BOX(bar), back, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(bar), forward, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(bar), reload, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(bar), entry, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(bar), security, FALSE, FALSE, 4);

    notebook = gtk_notebook_new();
    gtk_notebook_set_scrollable(GTK_NOTEBOOK(notebook), TRUE);
    gtk_notebook_set_show_border(GTK_NOTEBOOK(notebook), FALSE);
    GtkWidget *plus = gtk_button_new_with_label("+");
    gtk_button_set_relief(GTK_BUTTON(plus), GTK_RELIEF_NONE);
    gtk_widget_set_can_focus(plus, FALSE);
    g_signal_connect(plus, "clicked", G_CALLBACK(on_new_tab), NULL);
    gtk_widget_show(plus);
    gtk_notebook_set_action_widget(GTK_NOTEBOOK(notebook), plus, GTK_PACK_END);
    g_signal_connect(notebook, "switch-page", G_CALLBACK(on_switch), NULL);
    if (test_mode)
        g_signal_connect(notebook, "size-allocate", G_CALLBACK(on_allocate), NULL);

    status = gtk_label_new("");
    gtk_label_set_ellipsize(GTK_LABEL(status), PANGO_ELLIPSIZE_END);
    gtk_label_set_xalign(GTK_LABEL(status), 0);
    gtk_label_set_single_line_mode(GTK_LABEL(status), TRUE);
    gtk_widget_set_margin_start(status, 6);
    gtk_widget_set_margin_end(status, 6);
    gtk_widget_set_margin_top(status, 2);
    gtk_widget_set_margin_bottom(status, 2);

    GtkWidget *column = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_box_pack_start(GTK_BOX(column), bar, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(column), notebook, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(column), status, FALSE, FALSE, 0);
    gtk_container_add(GTK_CONTAINER(window), column);

    int opened = 0;
    for (int i = 1; i < argc; i++) {
        char *uri = typed_uri(argv[i]);
        if (uri) {
            open_uri(new_tab(NULL, opened == 0), uri);
            opened++;
        }
        g_free(uri);
    }
    if (!opened)
        start_page(new_tab(NULL, TRUE));
    gtk_widget_show_all(window);
    if (!opened)
        gtk_widget_grab_focus(entry);
    g_unix_signal_add(SIGTERM, quit, NULL);
    if (test_mode) {
        g_unix_signal_add(SIGUSR1, settle, NULL);
        say("test mode: one painting thread, no blinking, no animations");
    }
    say("started: JavaScript without JIT (JSC_useJIT=%s)", g_getenv("JSC_useJIT"));
    gtk_main();
    return 0;
}
