set -eo pipefail
mkdir -p output
node wave.js base.png --frames | ffmpeg -v error -threads 1 -f rawvideo -pix_fmt rgb24 -s 512x512 -r 30 -i - -c:v ffv1 -threads 1 -y output/frames.mkv
ffmpeg -v error -threads 1 -i output/frames.mkv -vf palettegen -frames:v 1 -y output/pal.png
ffmpeg -v error -threads 1 -i output/frames.mkv -i output/pal.png -filter_complex_threads 1 -lavfi 'paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle' -loop 0 -y output/Chameleon.gif
ls -lh output
