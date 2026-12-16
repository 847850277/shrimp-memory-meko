#!/usr/bin/env python3
"""Architecture and privacy gate; prints rule/file only, never matched secrets."""
from pathlib import Path
import ipaddress
import os
import re
import sys
import tomllib
from urllib.parse import urlsplit

root = Path(__file__).resolve().parents[1]
issues = []
manifest = tomllib.loads((root / 'Cargo.toml').read_text())
if manifest['workspace']['members'] != ['bin', 'server']:
    issues.append(('Cargo.toml', 'workspace boundary'))
lock = tomllib.loads((root / 'Cargo.lock').read_text())
for package in lock['package']:
    if any(term in package['name'].lower() for term in ['sqlite', 'mysql', 'sqlx', 'rbatis']):
        issues.append(('Cargo.lock', 'database dependency'))
for rel in ['server/src/mcp', 'server/src/storage/sqlite', 'server/src/storage/mysql', 'server/src/storage/mapper']:
    if (root / rel).exists():
        issues.append((rel, 'forbidden architecture path'))

files = []
for directory, dirs, names in os.walk(root):
    if Path(directory) == root:
        dirs[:] = [d for d in dirs if d not in {'.git', 'target'}]
    for name in names:
        files.append(str((Path(directory) / name).relative_to(root)))
allowed_hosts = {'github.com', 'myapi.zhengpengde.vip', 'docs.mekodata.ai', 'mcp.mekodata.ai', 'modelcontextprotocol.io', 'learn.chatgpt.com', 'code.claude.com', 'antigravity.google', 'opensource.org', 'docs.rs', 'crates.io', 'registry.npmjs.org', 'static.crates.io', 'index.crates.io'}
secret_patterns = [r'-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----', r'\bgh[pousr]_[A-Za-z0-9]{25,}\b', r'\bgithub_pat_[A-Za-z0-9_]{30,}\b', r'\bmko_tkn_[A-Za-z0-9_-]{16,}\b', r'\bsk-[A-Za-z0-9_-]{20,}\b', r'\bAKIA[A-Z0-9]{16}\b']
secret_patterns += [
    r'(?i)(?:^|[\s"\'\x60])(?:~|/[^\s]+)?/\.ssh/[\w.-]+',
    r'(?i)(?:^|\s)(?:MEKO_API_KEY|LLM_API_KEY|DATABASE_PASSWORD|MYSQL_PASSWORD|INGEST_TOKEN)\s*=\s*["\']?[a-zA-Z0-9_./+-]{16,}',
    r'(?i)(?:postgres(?:ql)?|mysql)://[^/@\s]+:[^@\s]+@',
    r'\bAIza[\w-]{35}\b',
]
for relative in sorted(set(filter(None, files))):
    path = root / relative
    if (path.name in {'.env', '.meko_key', 'id_rsa', 'id_ed25519'} or '.env.' in path.name
            or path.suffix in {'.pem', '.key', '.env', '.p12', '.pfx', '.ppk', '.secret'}
            or path.name.endswith('.snapshot.json')):
        issues.append((relative, 'credential file'))
    if path.is_symlink():
        issues.append((relative, 'unexpected symlink')); continue
    if not path.is_file():
        continue
    text = path.read_text()
    for pattern in secret_patterns:
        if re.search(pattern, text): issues.append((relative, 'credential signature'))
    for email in re.findall(r'[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}', text):
        if not email.endswith('@users.noreply.github.com'): issues.append((relative, 'personal email'))
    for address in re.findall(r'(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?![\w.])', text):
        try:
            ip = ipaddress.ip_address(address)
            if not ip.is_loopback and not ip.is_unspecified:
                issues.append((relative, 'non-loopback IP requires review'))
        except ValueError:
            pass
    for url in re.findall(r'https?://[^\s<>\)\]"\'`]+', text):
        try:
            host = urlsplit(url).hostname or ''
            if '{' in host or '$' in host: continue  # runtime URL interpolation
            if host in allowed_hosts or host == 'localhost': continue
            try:
                if ipaddress.ip_address(host).is_loopback: continue
            except ValueError:
                pass
            if host: issues.append((relative, 'domain outside reviewed public allowlist'))
        except ValueError:
            issues.append((relative, 'malformed URL'))

bin_source = '\n'.join(p.read_text() for p in (root/'bin/src').glob('*.rs'))
if 'MEKO_API_KEY' in bin_source or 'tools/call' in bin_source:
    issues.append(('bin/src', 'bin must use ingestion HTTP only'))
api_source = (root/'server/src/api/mod.rs').read_text()
if 'route("/mcp"' in api_source:
    issues.append(('server/src/api/mod.rs', 'production MCP server route'))
if not (root/'skills/shrimp-meko-recall/SKILL.md').is_file():
    issues.append(('skills', 'missing recall skill'))
if issues:
    for file, rule in sorted(set(issues)): print(f'FAIL: {rule}: {file}')
    sys.exit(1)
print(f'PASS: {len(set(filter(None, files)))} source files; architecture, credential signatures, email, IP and domain checks')
