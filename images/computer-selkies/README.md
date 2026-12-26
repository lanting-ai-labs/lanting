# Desktop streaming image

This image runs Selkies `2.3.1` (MPL-2.0) as an independent process beside
Xvfb and `gtk4-demo`, with `GSK_RENDERER=cairo` for software rendering.

```sh
docker build -t lanting-desktop:2.3.1 images/computer-selkies
docker run --rm --shm-size=2g -p 8080:8080 lanting-desktop:2.3.1
```

Selkies serves its single-port WebSocket/WebCodecs client on `8080`. In the
platform deployment it stays on a private network and the gateway exposes:

- `GET /computers/{id}/stream` as the authenticated WebSocket proxy;
- `GET /computers/{id}/desktop` as the shared playback page, opened directly
  on the web and inside NSH `WebView` on desktop and mobile.

The page detects `VideoDecoder` and selects WebCodecs when available. When the
runtime lacks WebCodecs, including iOS before 16.4, it keeps rendering JPEG
frames. The playback page accepts the same bearer/PAT authentication as the
stream endpoint and never embeds a credential in its HTML.

Keep the Selkies port private. Do not copy provider credentials or host secrets
into the image.
