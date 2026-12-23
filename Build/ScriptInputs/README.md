# Frozen script compatibility inputs

`retail-v1/manifest.json` identifies the exact operand audit, resolved layouts and
Core/Engine native reconciliation reports used by `Build/script_aot.py`.
Audit/layout JSON is gzip-compressed with no filename and `mtime=0`; native reports
are retained verbatim. Encoded and decoded SHA-256 values are checked before
constructing the corpus model. These are derived compatibility metadata, not a
retail asset installation or permission to redistribute the original game. Original
game rights remain with their respective owners; repository code licensing is
unchanged. Historical source paths in the manifest are provenance, never defaults.

Ordinary regeneration needs only this checkout and Python:

```sh
python3 -B Build/script_aot.py generate --all --states semantic --workspace-root crates --check
```

`--workspace-root` names the workspace **members directory**, not its parent.
The generated crates reject unowned files and symlinks; authored code belongs
outside them. Generation does not refresh inputs or extract installed game data.

## Separately reviewed input refresh

Use an explicit verified retail root and a new artifact directory. Preserve all
source/executable identities and applicable source/license information alongside
the review. The offline chain is:

1. `hp2_ucc_rust script-layout --data-root "$RETAIL" --output "$WORK/layouts.json"`
   produces resolved layouts with the matching build/ABI.
2. `Build/script_port.py census --data-root "$RETAIL" --layouts "$WORK/layouts.json"
   --output "$WORK/inventory.json"` inventories the package bytes.
3. `Build/script_port.py recover --inventory "$WORK/inventory.json" --data-root "$RETAIL"
   --layouts "$WORK/layouts.json" --exporter "$EXPORTER" --runtime "$DOTNET"
   --producer-dir "$PRODUCER" --output "$WORK/recovered"` runs the offline exporter.
   Supply the recovered operand audit explicitly to `audit-source --inventory
   "$WORK/inventory.json" --data-root "$RETAIL" --layouts "$WORK/layouts.json"
   --unit-audit "$UNIT_AUDIT" --output "$WORK/source-operand-audit.json"`.
4. Run the matching `native_frame_free_registry_reconciliation` behavioral target
   against those same retail packages. Retain its actual
   `core-registry-reconciliation.json` and `engine-registry-reconciliation.json`.
5. Freeze into a new, empty review directory (never implicitly from `out/`):

   ```sh
   python3 -B Build/script_aot.py freeze-inputs \
     --audit "$WORK/source-operand-audit.json" --layouts "$WORK/layouts.json" \
     --registry "$REGISTRY_REPORTS" --output "$WORK/retail-v-next"
   python3 -B Build/script_aot.py generate --all --states semantic \
     --snapshot "$WORK/retail-v-next" --workspace-root crates
   python3 -B Build/script_aot.py generate --all --states semantic \
     --snapshot "$WORK/retail-v-next" --workspace-root crates --check
   ```

Review the manifest identities and generated diff separately from behavior changes
before replacing the pinned snapshot. Explicit `--audit`, `--layouts`, `--registry`
remain supported together for offline extraction workflows; partial selections
fail instead of mixing private and pinned inputs. Frozen-input contracts are
`script_aot_input_contracts`; exact checked-in regeneration remains
`script_aot_regeneration`.
