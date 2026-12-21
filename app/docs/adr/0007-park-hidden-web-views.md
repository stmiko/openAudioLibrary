# 0007 Park web views instead of hiding them

Status: Accepted

## Context

The recording web player must keep playing while another page of the app is
shown. Measured with test pages: a media element in a hidden `WebView2`
(`IsVisible = false`) did not start playing after navigating to a new
document; a parked one (child window outside the client area, `IsVisible` on)
did, also with the window minimised.

## Decision

Web views that are not shown are parked outside the client area with their
size kept and `IsVisible` on; they are not hidden.

## Consequences

Whether the service's own player behaves the same when parked is not
verified.

Source: README "Limitations", `app/src/app/webview_host.rs`.
