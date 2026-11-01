#!/usr/bin/env python3
"""Hélix desktop session: the shell of ui/ in one fullscreen window, and nothing else.

Runs inside cage, a Wayland kiosk compositor, on tty1 (helix-desktop.service). It shows only
what the shell server serves on this machine (helix-shell.service): it refuses to navigate
anywhere else or to open new windows, and the page's own CSP refuses every outside request.
Every so often it writes to the journal what the desktop is showing about the immune system
(docs/sistema.md, hito D). With HELIX_DESKTOP_PROBE=1 (the test image) it also tries, once,
to reach outside the machine from the page, and says what stopped it.
"""

import os
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2  # noqa: E402

ORIGIN = "http://127.0.0.1:8090"
HOME = os.environ.get("HELIX_SHELL", ORIGIN + "/?unlock&open=security")
REPORT_SECS = 15
PROBE = os.environ.get("HELIX_DESKTOP_PROBE") == "1"
OUTSIDE = "http://198.51.100.7/"   # a documentation address (RFC 5737): outside, and nobody's
# What the desktop says about the immune system: the core widget's headline and sentence.
SHOWN = "[document.getElementById('w-core-head')?.textContent, document.getElementById('w-core-say')?.textContent].join(' | ')"


# Run in the page: a request outside, and whether the page's CSP is what refused it.
FETCH_OUTSIDE = """
const csp = new Promise((done) => document.addEventListener("securitypolicyviolation", (e) => done(e.blockedURI), { once: true }));
let out = "refused";
try { await fetch(url); out = "went out"; } catch (e) {}
const by = await Promise.race([csp, new Promise((done) => setTimeout(() => done(""), 3000))]);
return out + (by ? " by the page's CSP (" + by + ")" : ", but not by the CSP");
"""


def say(text):
    print(f"helix-desktop: {text}", flush=True)


def local(uri):
    return uri == ORIGIN or uri.startswith(ORIGIN + "/")


def on_decide(view, decision, kind):
    if kind == WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION:
        say(f"refused a new window: {decision.get_navigation_action().get_request().get_uri()}")
        decision.ignore()
        return True
    if kind == WebKit2.PolicyDecisionType.NAVIGATION_ACTION:
        uri = decision.get_navigation_action().get_request().get_uri()
        if not local(uri):
            say(f"refused to leave the machine: {uri}")
            decision.ignore()
            return True
    return False


def on_failed(view, event, uri, error):
    # The shell server may not be up yet: try again instead of showing an error page.
    if local(uri):
        say(f"the shell is not answering yet ({error.message}); trying again")
        GLib.timeout_add_seconds(2, retry, view)
    return True


def retry(view):
    view.load_uri(HOME)
    return False


def on_changed(view, event):
    global PROBE
    if event == WebKit2.LoadEvent.FINISHED:
        say(f"shell loaded: {view.get_uri()}")
        if PROBE and local(view.get_uri()):
            PROBE = False
            GLib.timeout_add_seconds(5, probe, view)


def probe(view):
    def fetched(view, result):
        try:
            say(f"probe: a request from the page to {OUTSIDE}: " + view.call_async_javascript_function_finish(result).to_string())
        except GLib.Error as e:
            say(f"probe: the request could not run: {e.message}")
        # Then the page itself tries to go there: decide-policy has to refuse it.
        view.evaluate_javascript(f"location.href = {OUTSIDE!r}", -1, None, None, None, None)
    say(f"probe: trying to reach {OUTSIDE} from the page")
    view.call_async_javascript_function(FETCH_OUTSIDE, -1, GLib.Variant("a{sv}", {"url": GLib.Variant("s", OUTSIDE)}),
                                        None, None, None, fetched)
    return False


def report(view):
    def done(view, result):
        try:
            say("shows: " + view.evaluate_javascript_finish(result).to_string())
        except GLib.Error as e:
            say(f"could not read the page: {e.message}")
    if not view.is_loading():
        view.evaluate_javascript(SHOWN, -1, None, None, None, done)
    return True


def main():
    view = WebKit2.WebView()
    settings = view.get_settings()
    # A local page: no plugins, no developer tools, nothing that reaches the files directly.
    settings.set_enable_developer_extras(False)
    settings.set_allow_file_access_from_file_urls(False)
    settings.set_allow_universal_access_from_file_urls(False)
    view.connect("decide-policy", on_decide)
    view.connect("load-failed", on_failed)
    view.connect("load-changed", on_changed)
    window = Gtk.Window(title="Hélix")
    window.connect("destroy", Gtk.main_quit)
    window.add(view)
    window.fullscreen()
    window.show_all()
    view.load_uri(HOME)
    GLib.timeout_add_seconds(REPORT_SECS, report, view)
    say(f"session started, showing {HOME}")
    Gtk.main()


if __name__ == "__main__":
    sys.exit(main())
