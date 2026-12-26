#!/usr/bin/env bash
set -euo pipefail

# Audition cute high-pitched voice presets for Rivet and apply the one you like!
# Usage:
#   ./scripts/test-companion-voices.sh           # plays all 5 presets so you can compare
#   ./scripts/test-companion-voices.sh 1         # applies preset #1 (etc.) to Rivet immediately

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/rivet"
VENV_DIR="${DATA_DIR}/kokoro-venv"
MODEL_DIR="${DATA_DIR}/kokoro-models"
SCRIPT_PATH="${DATA_DIR}/kokoro-tts.sh"
CFG_PATH="${XDG_CONFIG_HOME:-$HOME/.config}/rivet/companion-ai.toml"
LINE="Hey! Nice to see you again~ What are we working on tonight?"

play_wav() {
    pw-play "$1" 2>/dev/null || paplay "$1" 2>/dev/null || mpv --no-video --really-quiet "$1" 2>/dev/null || true
}

ensure_edge_tts() {
    if ! "${VENV_DIR}/bin/python" -c "import edge_tts" 2>/dev/null; then
        echo "==> Installing lightweight edge-tts into ${VENV_DIR}..."
        "${VENV_DIR}/bin/pip" install -q edge-tts
    fi
}

synth_edge() {
    local voice="$1" pitch="$2" rate="$3" out="$4" text="$5"
    local mp3="${out}.mp3"
    "${VENV_DIR}/bin/edge-tts" --voice "${voice}" --pitch="${pitch}" --rate="${rate}" --text "${text}" --write-media "${mp3}"
    ffmpeg -y -hide_banner -loglevel error -i "${mp3}" "${out}"
    rm -f "${mp3}"
}

install_edge_script() {
    local voice="$1" pitch="$2" rate="$3"
    cat > "${SCRIPT_PATH}" <<EOF
#!/usr/bin/env bash
set -euo pipefail
OUT_WAV="\${2:?output wav required}"
TEXT="\$(cat)"
MP3="\${OUT_WAV}.mp3"
"${VENV_DIR}/bin/edge-tts" --voice "${voice}" --pitch="${pitch}" --rate="${rate}" --text "\${TEXT}" --write-media "\${MP3}"
ffmpeg -y -hide_banner -loglevel error -i "\${MP3}" "\${OUT_WAV}"
rm -f "\${MP3}"
EOF
    chmod +x "${SCRIPT_PATH}"
    if [[ -f "${CFG_PATH}" ]]; then
        sed -i -E 's|^tts_mode\s*=.*|tts_mode = "script"|' "${CFG_PATH}"
        if grep -q '^tts_script' "${CFG_PATH}"; then
            sed -i -E "s|^tts_script\s*=.*|tts_script = \"${SCRIPT_PATH}\"|" "${CFG_PATH}"
        else
            printf 'tts_script = "%s"\n' "${SCRIPT_PATH}" >> "${CFG_PATH}"
        fi
    fi
    echo "Applied ${voice} (pitch=${pitch}, rate=${rate})! Talk to Rivet now (no restart needed)."
}

install_kokoro_preset() {
    local voice="$1" speed="$2" pitch="$3"
    ./scripts/setup-kokoro-tts.sh >/dev/null
    if [[ -f "${CFG_PATH}" ]]; then
        sed -i -E "s|^kokoro_voice\s*=.*|kokoro_voice = \"${voice}\"|" "${CFG_PATH}"
        sed -i -E "s|^kokoro_speed\s*=.*|kokoro_speed = ${speed}|" "${CFG_PATH}"
        sed -i -E "s|^kokoro_pitch\s*=.*|kokoro_pitch = ${pitch}|" "${CFG_PATH}"
    fi
    echo "Applied Kokoro ${voice} (speed=${speed}, pitch=+${pitch}st)! Talk to Rivet now."
}

CHOICE="${1:-}"
ensure_edge_tts

if [[ -n "${CHOICE}" ]]; then
    case "${CHOICE}" in
        1) install_edge_script "en-US-AnaNeural" "+6Hz" "+6%" ;;
        2) install_edge_script "en-US-AshleyNeural" "+28Hz" "+8%" ;;
        3) install_edge_script "en-US-JennyNeural" "+32Hz" "+8%" ;;
        4) install_kokoro_preset "jf_nezumi" "1.05" "3.5" ;;
        5) install_kokoro_preset "af_nicole+jf_nezumi" "1.05" "3.5" ;;
        *) echo "Choose 1..5"; exit 1 ;;
    esac
    exit 0
fi

TMP="/tmp/rivet-audition.wav"

echo "[1] Edge-TTS: AnaNeural (+6Hz) — iconic cute high-pitched anime/VTuber voice"
synth_edge "en-US-AnaNeural" "+6Hz" "+6%" "${TMP}" "${LINE}" && play_wav "${TMP}"

echo "[2] Edge-TTS: AshleyNeural (+28Hz) — Neuro-sama style bright playful cute voice"
synth_edge "en-US-AshleyNeural" "+28Hz" "+8%" "${TMP}" "${LINE}" && play_wav "${TMP}"

echo "[3] Edge-TTS: JennyNeural (+32Hz) — expressive cute-but-mature anime tone"
synth_edge "en-US-JennyNeural" "+32Hz" "+8%" "${TMP}" "${LINE}" && play_wav "${TMP}"

echo "[4] Kokoro (offline): jf_nezumi (+3.5st) — Japanese anime timbre speaking English"
printf "%s" "${LINE}" | "${SCRIPT_PATH}" "jf_nezumi" "${TMP}" "1.05" "3.5" && play_wav "${TMP}"

echo "[5] Kokoro (offline): af_nicole+jf_nezumi (+3.5st) — soft whispery-cute blend"
printf "%s" "${LINE}" | "${SCRIPT_PATH}" "af_nicole+jf_nezumi" "${TMP}" "1.05" "3.5" && play_wav "${TMP}"

rm -f "${TMP}"
echo ""
echo "Pick your favorite by running: ./scripts/test-companion-voices.sh <1|2|3|4|5>"
