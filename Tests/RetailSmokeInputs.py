#!/usr/bin/env python3
"""Read-only retail inventory/index verification shared by the current smoke runners.

The JSON inventory records every file's relative path, size and SHA-256, plus
manifest_sha256. Its root is informational so the same inventory is portable.
Integrity against this inventory is not authentication of original retail media.
"""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import re


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(65536), b''):
            digest.update(block)
    return digest.hexdigest()


def verify_retail(data_root: Path, inventory: Path) -> dict:
    root = data_root.resolve(strict=True)
    recorded = json.loads(inventory.read_text(encoding='utf-8'))
    files = recorded.get('files')
    if not isinstance(files, list) or not files:
        raise ValueError('expected a nonempty JSON retail file inventory')
    rows = {}
    folded = set()
    for row in files:
        name = row.get('path', '')
        relative = Path(name)
        if (not name or relative.is_absolute() or relative.as_posix() != name
                or '..' in relative.parts or '\\' in name
                or any(ord(c) < 32 or ord(c) == 127 for c in name)
                or name.casefold() in folded):
            raise ValueError(f'unsafe or duplicate inventory path: {name!r}')
        folded.add(name.casefold())
        path = root / relative
        for parent in (path, *path.parents):
            if parent == root:
                break
            if parent.is_symlink():
                raise ValueError(f'symlink in retail inventory path: {name}')
        if not path.is_file():
            raise ValueError(f'missing retail input: {name}')
        expected = row.get('sha256', '')
        if (not isinstance(row.get('size'), int) or row['size'] < 0
                or not isinstance(expected, str)
                or re.fullmatch('[0-9a-f]{64}', expected) is None
                or path.stat().st_size != row['size'] or sha256(path) != expected):
            raise ValueError(f'retail inventory mismatch: {name}')
        rows[name] = row
    actual = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file()}
    if actual != set(rows):
        raise ValueError(f'retail file set differs from inventory: missing={sorted(set(rows) - actual)}, extra={sorted(actual - set(rows))}')
    manifest_path = root / 'overlay-manifest.json'
    checksum_path = root / 'overlay-checksums.txt'
    manifest_digest = sha256(manifest_path)
    if recorded.get('manifest_sha256') != manifest_digest:
        raise ValueError('retail manifest identity differs from inventory')
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    entries = manifest.get('entries')
    provenance = manifest.get('provenance', {})
    if (manifest.get('format') != 'hp2-retail-data-overlay'
            or manifest.get('schema_version') != 3
            or manifest.get('profile') != 'retail-only'
            or not isinstance(entries, list) or not entries
            or manifest.get('summary', {}).get('entry_count') != len(entries)
            or provenance.get('prototype_asset_entry_count') != 0
            or provenance.get('prototype_template_input_count') != 0
            or provenance.get('asset_byte_sources') != ['retail']):
        raise ValueError('expected a complete retail-only overlay with no prototype inputs')
    indexed = set()
    for entry in entries:
        name = entry.get('path', '')
        row = rows.get(name)
        if (name in indexed or row is None or entry.get('source') not in ('retail', 'generated')
                or entry.get('size') != row['size'] or entry.get('sha256') != row['sha256']):
            raise ValueError(f'overlay index differs from verified inventory: {name!r}')
        indexed.add(name)
    if set(rows) != indexed | {'overlay-manifest.json', 'overlay-checksums.txt'}:
        raise ValueError('inventory must contain exactly the indexed files and overlay records')
    required = {'maps/startup.unr', 'maps/adv1willow.unr', 'maps/privetdr.unr',
                'system/default.ini', 'system/defuser.ini', 'system/core.u',
                'system/engine.u', 'system/hgame.u'}
    if not required.issubset({name.casefold() for name in indexed}):
        raise ValueError('required retail maps/configuration/script packages are missing')
    maps = sorted(name for name in indexed if name.casefold().startswith('maps/') and name.casefold().endswith('.unr'))
    if len(maps) != 42:
        raise ValueError(f'expected 42 indexed retail maps, got {len(maps)}')
    return {'profile': 'retail-only', 'manifest_sha256': manifest_digest,
            'checksums_sha256': sha256(checksum_path), 'inventory_sha256': sha256(inventory),
            'file_count': len(rows), 'entry_count': len(entries), 'provenance': provenance,
            'maps': maps, 'note': 'Inventory integrity, not original-media authentication.'}
