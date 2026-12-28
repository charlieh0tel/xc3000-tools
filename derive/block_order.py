#!/usr/bin/env python3
"""Find the order of MakeBits's records of the blocks.

    XACT_TREE=... python3 -I derive/block_order.py

After the configuration, MakeBits writes a record for every block of the
die, with the name the design gives it.  A design that names every block
for itself shows their order.  Writes tables/block_order.txt.
"""

import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import xact  # noqa: E402

PART = "XC3042"
LINE = re.compile(r"^(row|col|mux)\.")
# A zero, which storage is in use, a zero, and the length of the name.
RECORD_BYTES = 4
# The letter and count before the records.
RECORDS = re.compile(rb"\xffB(..)", re.DOTALL)
HEADER = f"""\
# The blocks of an {PART} in the order of MakeBits's records of them,
# written by derive/block_order.py from XACT 6.0.1's output; - for a block
# with no name in the tables.
"""


def main():
    nodes = set()
    for line in (xact.TABLES / f"{PART.lower()}.txt").read_text().splitlines():
        kind, *words = line.split()
        if kind in ("wire", "pass", "fixed"):
            nodes.update(word for word in words[:2] if not LINE.match(word))
    blocks = sorted({node.rsplit(".", 1)[0] for node in nodes})
    # A name has no dot.
    body = [f"Nameblk {block} N{number}" for number, block in enumerate(blocks)]
    bitstream, output = xact.makebits("block-order", [xact.lca(PART, body)])[0]
    if bitstream is None:
        raise SystemExit(output)
    start = RECORDS.search(bitstream, bitstream.index(xact.PREAMBLE) + xact.FRAMES * xact.FRAME_BITS // 8)
    place, order = start.end(), []
    for _ in range(int.from_bytes(start[1], "big")):
        length = bitstream[place + RECORD_BYTES - 1]
        place += RECORD_BYTES
        name = bitstream[place:place + length].rstrip(b"\0").decode("ascii")
        place += length
        order.append(blocks[int(name[1:])] if name else "-")
    if place != len(bitstream) or set(order) - {"-"} != set(blocks):
        raise SystemExit("the records are not what they were thought to be")
    (xact.TABLES / "block_order.txt").write_text(HEADER + "".join(f"{block}\n" for block in order))
    print(f"{len(order)} records, {order.count('-')} of no block known")


if __name__ == "__main__":
    main()
