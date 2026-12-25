"""Checks macOS programs without a Mac: the minimum macOS version, and the ad-hoc signature (required on arm64).

  python3 scripts/apple-sdk/verify.py FILE...

macOS immediately kills an arm64 program whose signature is missing or does not match its contents.
"""
import hashlib
import pathlib
import struct
import sys

ARM64 = 0x0100000C
LC_CODE_SIGNATURE, LC_BUILD_VERSION = 0x1D, 0x32
ADHOC = 0x2


def load_commands(data):
    magic, cpu, _, _, count = struct.unpack_from('<5I', data)
    assert magic == 0xFEEDFACF, 'not a 64-bit Mach-O file'
    commands, at = {}, 32
    for _ in range(count):
        kind, size = struct.unpack_from('<2I', data, at)
        commands[kind] = struct.unpack_from('<2I', data, at + 8)
        at += size
    return cpu, commands


def check_signature(data, start, size):
    assert start + size == len(data), 'the signature is not at the end of the file'
    magic, _, blobs = struct.unpack_from('>3I', data, start)
    assert magic == 0xFADE0CC0, 'the signature container is damaged'
    offsets = dict(struct.unpack_from('>2I', data, start + 12 + 8 * i) for i in range(blobs))
    at = start + offsets[0]  # CodeDirectory
    magic, _, _, flags, hashes, _, _, pages, limit = struct.unpack_from('>9I', data, at)
    hash_size, hash_type, _, page_bits = struct.unpack_from('4B', data, at + 36)
    assert magic == 0xFADE0C02 and flags & ADHOC, 'not an ad-hoc signature'
    assert (hash_size, hash_type) == (32, 2), 'the hash is not SHA-256'
    assert limit == start and pages == -(-limit >> page_bits), 'the signature does not cover the whole file'
    for page in range(pages):
        content = data[page << page_bits:min((page + 1) << page_bits, limit)]
        expected = data[at + hashes + 32 * page:][:32]
        assert hashlib.sha256(content).digest() == expected, f'page {page} does not match its hash'


for path in map(pathlib.Path, sys.argv[1:]):
    data = path.read_bytes()
    try:
        cpu, commands = load_commands(data)
        major = commands[LC_BUILD_VERSION][1] >> 16
        assert major <= 11, f'needs macOS {major}'
        if LC_CODE_SIGNATURE in commands:
            check_signature(data, *commands[LC_CODE_SIGNATURE])
        else:
            assert cpu != ARM64, 'no signature'
    except (AssertionError, KeyError) as error:
        sys.exit(f'{path}: {error}')
