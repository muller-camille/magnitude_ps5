#!/bin/bash
# Turns AtomicChat's Qwen4-35B-A3B-Uncensored AD-IQ4_XS (shard 1) into what the engine reads, the way strata-ps5's
# qwen4/scripts/prepare-model.sh does for the GSQ-RCO model (on the PS5, as ps5). Stop the server first: the
# conversion needs the RAM. Re-running skips the steps that are done.
#   iq4xs-trunk40.gguf   the 40 model layers without the draft layer (qwen4_split_gguf.py)
#   pack-iq4xs-eb/       the engine's pack: dense weights, every expert one [gate | up | down] blob in experts.bin
#   mtp-rt-en-q2k-d7/    the drafter from this model's own draft layer (blk.40, Q8_0 here), experts re-quantized to Q2_K
# Shared with the GSQ-RCO model (links, nothing copied): the n-gram table as shard 2 (AtomicChat's Q8_0 shard 2 is
# byte-identical to it, SHA-256 537fac73...; the IQ4_XS upload pairs a smaller quant of the same table), the picture
# tower (mmproj), the expert start profile and the tokenizer folder.
set -eu
SRC=/data/build/q4/Strata-v0229
TOOLS=$SRC/terminal/tools
HERE=/home/ps5/strata-ps5/qwen4/scripts
BASE=/data/models/qwen4-35b-a3b-gsq-rco
M=/data/models/qwen4-35b-a3b-uncensored
S1=Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf
S2=Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00002-of-00002.gguf
cd "$M"
[ -f "$S1" ] || { echo "no $M/$S1: the download is not finished"; exit 1; }
step() { echo "[$(date +%T)] $*"; }

ln -sfn "$BASE/ngram/Qwen4-35B-A3B-ngram-Q8_0.gguf" "$S2"
ln -sfn "$BASE/mmproj-Qwen4-35B-A3B-BF16.gguf" mmproj-Qwen4-35B-A3B-BF16.gguf
ln -sfn "$BASE/profile-strp-perbyte.bin" profile-strp-perbyte.bin

if [ ! -f iq4xs-trunk40.gguf ]; then
  step "trunk: split"
  python3 "$TOOLS/qwen4_split_gguf.py" --gguf "$S1" --out iq4xs-trunk40.gguf.part
  mv iq4xs-trunk40.gguf.part iq4xs-trunk40.gguf
fi
if [ ! -f pack-iq4xs-eb/experts.bin ]; then
  step "pack with experts.bin"
  rm -rf pack-iq4xs-eb
  python3 "$TOOLS/iq_pack.py" --gguf iq4xs-trunk40.gguf --out pack-iq4xs-eb --compat-bf16 --experts-bin
fi
if [ ! -f mtp-rt-en-q2k-d7/experts.bin ]; then
  step "drafter: runtime from blk.40"
  rm -rf mtp-rt-d7 mtp-rt-en-d7 mtp-rt-en-q2k-d7
  python3 "$TOOLS/mtp_qwen4_rt_ps5.py" --gguf "$S1" --out mtp-rt-d7
  mkdir -p mtp-rt-en-d7
  cp mtp-rt-d7/dense.bin mtp-rt-d7/dense.txt mtp-rt-d7/experts.bin mtp-rt-d7/experts.txt mtp-rt-en-d7/
  cp "$SRC/terminal/data/draft_vocab_en.bin" mtp-rt-en-d7/draft_vocab.bin
  step "drafter: Q2_K experts"
  PYTHONPATH="$SRC/engine/third_party/strata-gguf-py" python3 "$HERE/mtp_requant.py" --src mtp-rt-en-d7 --out mtp-rt-en-q2k-d7 --type q2_k
fi
step "done"
ls -la "$M" "$M/pack-iq4xs-eb" "$M/mtp-rt-en-q2k-d7"
df -h /data | tail -1
