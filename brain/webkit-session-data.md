# WebKit session data

- WebKitGTK 2.54.5 includes submitted POST bodies in serialized WebView session state. A loopback password form submitted after the initial load left both dummy field values in the serialized bytes.
- An immediate submit or HTTP 204 response missed the issue in the first probe. Use a delayed submit and a 200 response to reproduce it.
- Persist only navigation URLs and scroll coordinates. Keep opaque WebKit state out of SQLite and logs.
