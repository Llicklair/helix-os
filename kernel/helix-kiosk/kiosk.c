// helix-kiosk: Hélix's desktop session (docs/nucleo.md, hito N13). The shell of ui/ in one
// fullscreen window, and nothing else, as os/rootfs/usr/lib/helix/desktop/kiosk.py does on
// Hélix Live; in C, because Python's GObject bindings make each callback with libffi, and
// libffi asks for a page that is writable and executable at once, which Hélix never gives.
//
// It shows only what the shell server (ui/serve.py) serves on this machine: it refuses to
// navigate anywhere else or to open new windows, and the page's own CSP refuses every outside
// request. Every so often it writes what the desktop is showing about the immune system. If
// the web process dies, it loads the shell again. HELIX_DESKTOP_PROBE=1 tries once to reach
// outside the machine from the page, and says what stopped it. HELIX_DESKTOP_TEST=1 (the
// boot that compares Hélix with Linux) stops every animation and fixes the page's clock at
// HELIX_DESKTOP_NOW (milliseconds since 1970); on SIGUSR1 it stops the page's timers and paints
// the whole page again, and says "settled" and which windows are open, so that two screenshots
// can be equal.
#include <glib-unix.h>
#include <gtk/gtk.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <webkit2/webkit2.h>

#define ORIGIN "http://127.0.0.1:8090"
#define REPORT_SECS 15
#define OUTSIDE "http://198.51.100.7/" // a documentation address (RFC 5737): outside, and nobody's

// What the desktop says about the immune system: the core widget's headline and sentence.
static const char *SHOWN = "[document.getElementById('w-core-head')?.textContent, "
                           "document.getElementById('w-core-say')?.textContent].join(' | ')";

// Run in the page: a request outside, and whether the page's CSP is what refused it.
static const char *FETCH_OUTSIDE =
    "const csp = new Promise((done) => document.addEventListener(\"securitypolicyviolation\", (e) => "
    "done(e.blockedURI), { once: true }));\n"
    "let out = \"refused\";\n"
    "try { await fetch(url); out = \"went out\"; } catch (e) {}\n"
    "const by = await Promise.race([csp, new Promise((done) => setTimeout(() => done(\"\"), 3000))]);\n"
    "return out + (by ? \" by the page's CSP (\" + by + \")\" : \", but not by the CSP\");\n";

// The test boot: nothing moves, and the clock says the same time on both systems.
static const char *STILL = "*, *::before, *::after { animation: none !important; transition: none !important; "
                           "caret-color: transparent !important; }";
static const char *FIXED_CLOCK =
    "(() => { const fixed = %s; const Real = Date;\n"
    "  class Fixed extends Real { constructor(...a) { if (a.length === 0) super(fixed); else super(...a); }\n"
    "    static now() { return fixed; } }\n"
    "  globalThis.Date = Fixed; })();";
// The page repaints part of the screen with each of its timers (its clock, what it asks the
// shell server), and the edges of a card come out one level apart depending on which part was
// painted last. Before a screenshot (SIGUSR1) the page's timers stop and the whole page is
// painted again: what is on the screen no longer depends on when the picture is taken.
static const char *SETTLE =
    "for (let id = 1; id < 100000; id++) { clearTimeout(id); clearInterval(id); }\n"
    "document.documentElement.style.visibility = 'hidden';\n"
    "await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));\n"
    "document.documentElement.style.visibility = '';\n"
    "await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));\n"
    "const windows = [...document.querySelectorAll('section.window')].map((w) => w.getAttribute('aria-label')).join(', ');\n"
    // C1: and the windows of programs the taskbar shows, if any (nothing more said if none).
    "const native = [...document.querySelectorAll('#task-native .task')].map((b) => b.dataset.label);\n"
    "return windows + (native.length ? '; taskbar: ' + native.join(', ') : '');\n";

static const char *home;
static gboolean probe_pending;
static WebKitWebView *shown;

static void say(const char *fmt, ...) G_GNUC_PRINTF(1, 2);
static void say(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fputs("helix-desktop: ", stdout);
    vfprintf(stdout, fmt, ap);
    fputc('\n', stdout);
    fflush(stdout);
    va_end(ap);
}

static gboolean local(const char *uri) {
    size_t n = strlen(ORIGIN);
    return uri && strncmp(uri, ORIGIN, n) == 0 && (uri[n] == '\0' || uri[n] == '/');
}

static const char *uri_of(WebKitPolicyDecision *decision) {
    WebKitNavigationAction *action =
        webkit_navigation_policy_decision_get_navigation_action(WEBKIT_NAVIGATION_POLICY_DECISION(decision));
    return webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
}

static gboolean on_decide(WebKitWebView *view, WebKitPolicyDecision *decision, WebKitPolicyDecisionType kind,
                          gpointer data) {
    (void)view, (void)data;
    if (kind == WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION) {
        say("refused a new window: %s", uri_of(decision));
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    if (kind == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION && !local(uri_of(decision))) {
        say("refused to leave the machine: %s", uri_of(decision));
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    return FALSE;
}

static gboolean retry(gpointer view) {
    webkit_web_view_load_uri(WEBKIT_WEB_VIEW(view), home);
    return G_SOURCE_REMOVE;
}

// The shell server may not be up yet: try again instead of showing an error page.
static gboolean on_failed(WebKitWebView *view, WebKitLoadEvent event, gchar *uri, GError *error, gpointer data) {
    (void)event, (void)data;
    if (local(uri)) {
        say("the shell is not answering yet (%s); trying again", error->message);
        g_timeout_add_seconds(2, retry, view);
    }
    return TRUE;
}

// Then the page itself tries to go there: decide-policy has to refuse it.
static void fetched(GObject *view, GAsyncResult *result, gpointer data) {
    (void)data;
    GError *error = NULL;
    JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(view), result, &error);
    if (value) {
        char *text = jsc_value_to_string(value);
        say("probe: a request from the page to %s: %s", OUTSIDE, text);
        g_free(text);
        g_object_unref(value);
    } else {
        say("probe: the request could not run: %s", error->message);
        g_error_free(error);
    }
    webkit_web_view_evaluate_javascript(WEBKIT_WEB_VIEW(view), "location.href = '" OUTSIDE "'", -1, NULL, NULL,
                                        NULL, NULL, NULL);
}

static gboolean probe(gpointer view) {
    say("probe: trying to reach %s from the page", OUTSIDE);
    GVariantBuilder args;
    g_variant_builder_init(&args, G_VARIANT_TYPE("a{sv}"));
    g_variant_builder_add(&args, "{sv}", "url", g_variant_new_string(OUTSIDE));
    webkit_web_view_call_async_javascript_function(WEBKIT_WEB_VIEW(view), FETCH_OUTSIDE, -1,
                                                   g_variant_builder_end(&args), NULL, NULL, NULL, fetched, NULL);
    return G_SOURCE_REMOVE;
}

static void on_changed(WebKitWebView *view, WebKitLoadEvent event, gpointer data) {
    (void)data;
    if (event != WEBKIT_LOAD_FINISHED)
        return;
    const char *uri = webkit_web_view_get_uri(view);
    say("shell loaded: %s", uri);
    if (probe_pending && local(uri)) {
        probe_pending = FALSE;
        g_timeout_add_seconds(5, probe, view);
    }
}

static void on_terminated(WebKitWebView *view, WebKitWebProcessTerminationReason reason, gpointer data) {
    (void)data;
    say("the web process ended (%s); loading the shell again",
        reason == WEBKIT_WEB_PROCESS_CRASHED             ? "crashed"
        : reason == WEBKIT_WEB_PROCESS_EXCEEDED_MEMORY_LIMIT ? "out of memory"
                                                         : "ended");
    g_timeout_add_seconds(1, retry, view);
}

static void reported(GObject *view, GAsyncResult *result, gpointer data) {
    (void)data;
    GError *error = NULL;
    JSCValue *value = webkit_web_view_evaluate_javascript_finish(WEBKIT_WEB_VIEW(view), result, &error);
    if (value) {
        char *text = jsc_value_to_string(value);
        say("shows: %s", text);
        g_free(text);
        g_object_unref(value);
    } else {
        say("could not read the page: %s", error->message);
        g_error_free(error);
    }
}

static gboolean report(gpointer view) {
    if (!webkit_web_view_is_loading(WEBKIT_WEB_VIEW(view)))
        webkit_web_view_evaluate_javascript(WEBKIT_WEB_VIEW(view), SHOWN, -1, NULL, NULL, NULL, reported, NULL);
    return G_SOURCE_CONTINUE;
}

static void settled(GObject *view, GAsyncResult *result, gpointer data) {
    (void)data;
    GError *error = NULL;
    JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(view), result, &error);
    if (value) {
        char *windows = jsc_value_to_string(value);
        say("settled; windows: %s", windows);
        g_free(windows);
        g_object_unref(value);
    } else {
        say("could not settle the page: %s", error->message);
        g_error_free(error);
    }
}

static gboolean settle(gpointer data) {
    (void)data;
    webkit_web_view_call_async_javascript_function(shown, SETTLE, -1, NULL, NULL, NULL, NULL, settled, NULL);
    return G_SOURCE_CONTINUE;
}

static void hold_still(WebKitWebView *view) {
    const char *now = getenv("HELIX_DESKTOP_NOW");
    char *clock = g_strdup_printf(FIXED_CLOCK, now && *now ? now : "1793786400000");
    WebKitUserContentManager *content = webkit_web_view_get_user_content_manager(view);
    WebKitUserStyleSheet *still = webkit_user_style_sheet_new(STILL, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
                                                              WEBKIT_USER_STYLE_LEVEL_USER, NULL, NULL);
    WebKitUserScript *fixed = webkit_user_script_new(clock, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
                                                     WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
    webkit_user_content_manager_add_style_sheet(content, still);
    webkit_user_content_manager_add_script(content, fixed);
    webkit_user_style_sheet_unref(still);
    webkit_user_script_unref(fixed);
    g_free(clock);
    g_unix_signal_add(SIGUSR1, settle, NULL);
    say("test mode: no animations, the page's clock fixed at %s", now && *now ? now : "1793786400000");
}

int main(int argc, char **argv) {
    // C1 (docs/ampliacion.md): GTK gives the program's name to the window as its app_id, and
    // helix-display knows the desktop by it: at the bottom, over the whole screen, unframed.
    g_set_prgname("helix-desktop");
    gtk_init(&argc, &argv);
    home = getenv("HELIX_SHELL");
    if (!home || !*home)
        home = ORIGIN "/?unlock&open=security";
    probe_pending = g_strcmp0(getenv("HELIX_DESKTOP_PROBE"), "1") == 0;

    WebKitWebView *view = WEBKIT_WEB_VIEW(webkit_web_view_new());
    shown = view;
    // A local page: no developer tools, nothing that reaches the files directly.
    WebKitSettings *settings = webkit_web_view_get_settings(view);
    webkit_settings_set_enable_developer_extras(settings, FALSE);
    webkit_settings_set_allow_file_access_from_file_urls(settings, FALSE);
    webkit_settings_set_allow_universal_access_from_file_urls(settings, FALSE);
    if (g_strcmp0(getenv("HELIX_DESKTOP_TEST"), "1") == 0)
        hold_still(view);
    g_signal_connect(view, "decide-policy", G_CALLBACK(on_decide), NULL);
    g_signal_connect(view, "load-failed", G_CALLBACK(on_failed), NULL);
    g_signal_connect(view, "load-changed", G_CALLBACK(on_changed), NULL);
    g_signal_connect(view, "web-process-terminated", G_CALLBACK(on_terminated), NULL);

    GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window), "Hélix");
    g_signal_connect(window, "destroy", G_CALLBACK(gtk_main_quit), NULL);
    gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));
    gtk_window_fullscreen(GTK_WINDOW(window));
    gtk_widget_show_all(window);
    webkit_web_view_load_uri(view, home);
    g_timeout_add_seconds(REPORT_SECS, report, view);
    say("session started, showing %s", home);
    gtk_main();
    return 0;
}
