#!/usr/bin/env bash
set -euo pipefail

# Sets up lightweight local Kokoro-82M ONNX TTS for Rivet's desktop companion
# using an isolated virtualenv in ~/.local/share/rivet/kokoro-venv (no Docker needed).

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/rivet"
VENV_DIR="${DATA_DIR}/kokoro-venv"
MODEL_DIR="${DATA_DIR}/kokoro-models"
SCRIPT_PATH="${DATA_DIR}/kokoro-tts.sh"
CFG_PATH="${XDG_CONFIG_HOME:-$HOME/.config}/rivet/companion-ai.toml"

mkdir -p "${MODEL_DIR}" "$(dirname "${CFG_PATH}")"

echo "==> 1. Creating Python virtualenv at ${VENV_DIR}..."
python3 -m venv "${VENV_DIR}"
"${VENV_DIR}/bin/pip" install --upgrade pip
"${VENV_DIR}/bin/pip" install kokoro-onnx soundfile

echo "==> 2. Downloading Kokoro v1.0 ONNX model & voices (~337 MB total)..."
download_verified() {
    local url="$1"
    local dest="$2"
    local min_bytes="$3"
    local cur_bytes=0
    if [[ -f "${dest}" ]]; then
        cur_bytes="$(stat -c%s "${dest}" 2>/dev/null || echo 0)"
    fi
    if (( cur_bytes < min_bytes )); then
        rm -f "${dest}" "${dest}.tmp"
        curl -L --fail --retry 3 --progress-bar -o "${dest}.tmp" "${url}"
        local got_bytes
        got_bytes="$(stat -c%s "${dest}.tmp" 2>/dev/null || echo 0)"
        if (( got_bytes < min_bytes )); then
            rm -f "${dest}.tmp"
            echo "[ERROR] Download of $(basename "${dest}") was incomplete (${got_bytes} bytes)."
            exit 1
        fi
        mv -f "${dest}.tmp" "${dest}"
    fi
}

download_verified \
    "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.onnx" \
    "${MODEL_DIR}/kokoro-v1.0.onnx" \
    250000000
download_verified \
    "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin" \
    "${MODEL_DIR}/voices-v1.0.bin" \
    20000000

echo "==> 3. Installing local Kokoro helper script at ${SCRIPT_PATH}..."
cat > "${SCRIPT_PATH}" <<EOF
#!/usr/bin/env bash
set -euo pipefail
VOICE="\${1:-af_sky}"
OUT_WAV="\${2:?output wav required}"
SPEED="\${3:-1.05}"
PITCH_ST="\${4:-2.5}"
TEXT="\$(cat)"
RAW_WAV="\${OUT_WAV}.raw.wav"
"${VENV_DIR}/bin/python" - "\${VOICE}" "\${RAW_WAV}" "\${SPEED}" "\${TEXT}" <<'PY'
import sys, numpy as np, soundfile as sf
from kokoro_onnx import Kokoro

voice_spec, out_wav, speed_s, text = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
speed = max(0.7, min(1.4, float(speed_s)))
kokoro = Kokoro("${MODEL_DIR}/kokoro-v1.0.onnx", "${MODEL_DIR}/voices-v1.0.bin")

# Supports single voice ("af_sky") or blended voices ("af_sky+af_heart")
parts = [p.strip() for p in voice_spec.split("+") if p.strip()]
if len(parts) > 1:
    styles = [kokoro.get_voice_style(p) for p in parts]
    voice = np.mean(styles, axis=0)
else:
    voice = parts[0] if parts else "af_sky"

samples, sr = kokoro.create(text, voice=voice, speed=speed, lang="en-us")
sf.write(out_wav, samples, sr)
PY

# Apply crisp cute pitch + slight formant lift via ffmpeg when PITCH_ST != 0
if command -v ffmpeg >/dev/null 2>&1 && awk "BEGIN {exit !(\${PITCH_ST} != 0)}"; then
    RATIO="\$(awk "BEGIN {printf \"%.6f\", 2^(\${PITCH_ST}/12.0)}")"
    INV_RATIO="\$(awk "BEGIN {printf \"%.6f\", 1.0/(\${RATIO})}")"
    SR="\$(ffprobe -v error -select_streams a:0 -show_entries stream=sample_rate -of csv=p=0 "\${RAW_WAV}" 2>/dev/null || echo 24000)"
    NEW_SR="\$(awk "BEGIN {printf \"%d\", \${SR} * \${RATIO}}")"
    ffmpeg -y -hide_banner -loglevel error -i "\${RAW_WAV}" \
        -af "asetrate=\${NEW_SR},aresample=\${SR},atempo=\${INV_RATIO}" \
        "\${OUT_WAV}"
    rm -f "\${RAW_WAV}"
else
    mv -f "\${RAW_WAV}" "\${OUT_WAV}"
fi
EOF
chmod +x "${SCRIPT_PATH}"

echo "==> 4. Enabling cute high-pitched Kokoro voice (af_sky +2.5st) in ${CFG_PATH}..."
if [[ -f "${CFG_PATH}" ]]; then
    sed -i -E 's|^tts_mode\s*=.*|tts_mode = "script"|' "${CFG_PATH}"
    sed -i -E 's|^kokoro_voice\s*=.*|kokoro_voice = "af_sky"|' "${CFG_PATH}"
    sed -i -E 's|^kokoro_speed\s*=.*|kokoro_speed = 1.05|' "${CFG_PATH}"
    if grep -q '^kokoro_pitch' "${CFG_PATH}"; then
        sed -i -E 's|^kokoro_pitch\s*=.*|kokoro_pitch = 2.5|' "${CFG_PATH}"
    else
        printf 'kokoro_pitch = 2.5\n' >> "${CFG_PATH}"
    fi
    if grep -q '^tts_script' "${CFG_PATH}"; then
        sed -i -E "s|^tts_script\s*=.*|tts_script = \"${SCRIPT_PATH}\"|" "${CFG_PATH}"
    else
        printf 'tts_script = "%s"\n' "${SCRIPT_PATH}" >> "${CFG_PATH}"
    fi
fi

echo "==> 5. Testing Rivet's new cute voice (af_sky, +2.5 semitones)..."
TEST_WAV="/tmp/rivet-kokoro-test.wav"
printf "Hey! Does this cuter voice fit me better now?" | "${SCRIPT_PATH}" "af_sky" "${TEST_WAV}" "1.05" "2.5"
pw-play "${TEST_WAV}" || paplay "${TEST_WAV}" || mpv --no-video --really-quiet "${TEST_WAV}" || true
rm -f "${TEST_WAV}"

echo ""
echo "Kokoro TTS is ready! You can tweak kokoro_voice (af_sky, af_sky+af_heart, af_nicole) and kokoro_pitch (e.g. 2.0 to 4.0) in ${CFG_PATH}."
