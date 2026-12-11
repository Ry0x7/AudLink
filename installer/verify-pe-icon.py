"""Fail unless every given PE file embeds RT_ICON (3) and RT_GROUP_ICON (14) resources.

usage: python installer/verify-pe-icon.py [--expect-gui] <file.exe> [<file.exe> ...]
Prints each RT_ICON frame's encoding (DIB = BITMAPINFOHEADER, PNG) for the CI log.
--expect-gui also requires the optional-header Subsystem to be 2 (WINDOWS_GUI, no console).
"""
import struct
import sys

RT_ICON, RT_GROUP_ICON = 3, 14
IMAGE_SUBSYSTEM_WINDOWS_GUI = 2


def check(path: str, expect_gui: bool = False) -> bool:
    with open(path, "rb") as f:
        d = f.read()
    pe = struct.unpack_from("<I", d, 0x3C)[0]
    if d[pe:pe + 4] != b"PE\0\0":
        print(f"{path}: not a PE image")
        return False
    nsec, opt_size = struct.unpack_from("<H", d, pe + 6)[0], struct.unpack_from("<H", d, pe + 20)[0]
    opt = pe + 24
    pe32_plus = struct.unpack_from("<H", d, opt)[0] == 0x20B
    subsystem = struct.unpack_from("<H", d, opt + 68)[0]  # same offset in PE32 and PE32+
    rsrc_rva = struct.unpack_from("<I", d, opt + (112 if pe32_plus else 96) + 2 * 8)[0]
    sections = [struct.unpack_from("<IIII", d, opt + opt_size + 40 * i + 8) for i in range(nsec)]

    def file_offset(rva: int) -> int:
        for vsize, va, raw_size, raw_ptr in sections:
            if va <= rva < va + max(vsize, raw_size):
                return raw_ptr + rva - va
        raise ValueError(f"RVA {rva:#x} outside all sections")

    if not rsrc_rva:
        print(f"{path}: no .rsrc directory")
        return False
    base = file_offset(rsrc_rva)

    def entries(off: int):
        named, ids = struct.unpack_from("<HH", d, base + off + 12)
        return [struct.unpack_from("<II", d, base + off + 16 + 8 * k) for k in range(named + ids)]

    def leaves(off: int):
        for _, child in entries(off):
            if child & 0x80000000:
                yield from leaves(child & 0x7FFFFFFF)
            else:
                yield struct.unpack_from("<II", d, base + child)  # (data RVA, size)

    types = {name: child for name, child in entries(0) if not name & 0x80000000}
    ok = RT_ICON in types and RT_GROUP_ICON in types
    frames = []
    if RT_ICON in types:
        for rva, size in leaves(types[RT_ICON] & 0x7FFFFFFF):
            blob = d[file_offset(rva):file_offset(rva) + size]
            if blob[:4] == b"\x89PNG":
                frames.append(f"PNG {struct.unpack_from('>I', blob, 16)[0]}px")
            elif struct.unpack_from("<I", blob)[0] == 40:
                frames.append(f"DIB {struct.unpack_from('<i', blob, 4)[0]}px")
            else:
                frames.append("unknown")
    groups = sum(1 for _ in leaves(types[RT_GROUP_ICON] & 0x7FFFFFFF)) if RT_GROUP_ICON in types else 0
    print(f"{path}: RT_ICON x{len(frames)} [{', '.join(frames)}], RT_GROUP_ICON x{groups} -> {'OK' if ok else 'MISSING'}")
    if expect_gui:
        gui = subsystem == IMAGE_SUBSYSTEM_WINDOWS_GUI
        print(f"{path}: Subsystem == {subsystem} -> {'2 WINDOWS_GUI OK' if gui else 'NOT WINDOWS_GUI (console window would open)'}")
        ok = ok and gui
    return ok


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    args = sys.argv[1:]
    expect_gui = "--expect-gui" in args
    paths = [a for a in args if a != "--expect-gui"]
    if not paths:
        sys.exit(__doc__)
    sys.exit(0 if all([check(p, expect_gui) for p in paths]) else 1)
