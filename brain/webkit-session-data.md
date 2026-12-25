# WebKit session data

- WebKitGTK 2.54.5 includes submitted POST bodies in serialized WebView session state. A loopback password form submitted after the initial load left both dummy field values in the serialized bytes.
- An immediate submit or HTTP 204 response missed the issue in the first probe. Use a delayed submit and a 200 response to reproduce it.
- Persist only navigation URLs and scroll coordinates. Keep opaque WebKit state out of SQLite and logs.

## Tab hibernation

A sleeping tab drops its WebKit view and content manager. The tab keeps its ID and navigation data. Both explicit selection and closing the active tab go through `show_selected_tab`. Use `create_page` to reapply the current network session, permissions, zoom and content filters before loading.

The GTK driver uses a loopback event stream to distinguish unloading from hiding a tab. An open background tab keeps the connection alive. Hibernation disconnects it before the next selection. See [[webkit-script-worlds]] for the isolated form and scroll checks.
