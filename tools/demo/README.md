# Feature Demo Recorder

Reproducible headless showcase generator for `web`. It launches the real `web`
binary inside an isolated `Xvfb` + `matchbox-window-manager` session against
local curated demo pages (served through a tiny HTTP proxy so URLs appear as
`http://docs.demo/...` with zero external traffic), drives every feature via
`xdotool`, and composites keystroke keycaps + feature captions into both an MP4
video and an animated WebP.

## Requirements

- `web` installed (e.g. `./install.sh`)
- `Xvfb`, `matchbox-window-manager`, `xdotool`, `ffmpeg`, `xterm`, `vim`
- Python 3 with Pillow (`PIL`)
- Optional fonts: `fonts-inter`, `fonts-jetbrains-mono`

## Usage

```bash
python3 tools/demo/record.py
```

Outputs are written to `.qwork/demo/`:
- `.qwork/demo/web-demo.mp4` (1280×720 @ 30fps H.264)
- `.qwork/demo/web-demo.webp` (1080×608 @ 15fps animated WebP, looping)

To update the README demo asset after re-recording:

```bash
cp .qwork/demo/web-demo.webp docs/demo.webp
```

To tweak caption/keystroke overlay styling without re-recording the browser:

```bash
python3 tools/demo/record.py --skip-record
```
