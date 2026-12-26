# Optional desktop streaming image

This directory reserves the M7 desktop-streaming image boundary. The default
`images/computer` image provides terminal, exec and filesystem access only.

The production build must pin a reviewed Selkies release (MPL-2.0), run it as a
separate process from the agent, keep the WebSocket/WebCodecs endpoint behind
the gateway, and expose JPEG frames when WebCodecs is unavailable. Do not copy
provider credentials or host secrets into this image.
