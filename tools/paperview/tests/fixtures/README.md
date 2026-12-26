# PaperView protocol fixtures

The `*.ppfb.hex` files are complete, reviewable PPFB v2 Frame messages. Tests
strip comments and ASCII whitespace before decoding them. They pin protocol
headers, frame metadata, Mono1 polarity and row padding, and Gray8 luminance.

Keep personal media metadata, artwork and screenshots out of these fixtures.

The fixture frames are synthetic:

- `mono1-black-white-8x2.ppfb.hex`: black and white polarity endpoints.
- `mono1-odd-width-10x2.ppfb.hex`: MSB-first pixels with per-row padding.
- `gray8-gradient-8x2.ppfb.hex`: exact `0x00` through `0xff` luminance steps.
