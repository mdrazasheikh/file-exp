#!/bin/sh
# Downloads the local embedding model used for semantic search (Phase 4).
#
# This is a separate, explicitly-run script. The app itself NEVER downloads anything
# (CLAUDE.md rule 1) and only loads the model from <data-dir>/models/<name>/.
#
# Env: OE_DATA_DIR (default ~/Library/Application Support/onedrive-explorer)
set -eu

model=multilingual-e5-small
repo=intfloat/multilingual-e5-small
# Pinned revision: the files are immutable at this commit.
rev=614241f622f53c4eeff9890bdc4f31cfecc418b3
data=${OE_DATA_DIR:-"$HOME/Library/Application Support/onedrive-explorer"}
dest="$data/models/$model"

mkdir -p "$dest"
for f in config.json tokenizer.json model.safetensors; do
  if [ -s "$dest/$f" ]; then
    echo "have $f"
    continue
  fi
  echo "downloading $f"
  curl -fL --proto '=https' --tlsv1.2 --retry 3 -o "$dest/$f.part" \
    "https://huggingface.co/$repo/resolve/$rev/$f"
  mv "$dest/$f.part" "$dest/$f"
done

echo "verifying checksums"
cd "$dest"
shasum -a 256 -c <<'SUMS'
69137736cab8b8903a07fe8afaafdda25aac55415a12a55d1bffa9f581abf959  config.json
0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39  tokenizer.json
1a55775f53449dac10a2bcbc312469fac40b96d53198c407081a831f81c98477  model.safetensors
SUMS
echo "model installed in $dest"
