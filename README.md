# xc3000-tools

Tools for the configuration bitstreams of Xilinx's XC3000 family of
FPGAs.  They know the XC3042 and the XC3042A, in the PC84, PQ100 and
PG132 packages.

`xc3000-decode` decodes a bitstream to a design: logic blocks and their
functions, I/O blocks, clock buffers, 3-state buffers, pull-ups, options,
and the nets that join them.

    cargo run --release -- design.bit > design.json
    cargo run --release -- --part xc3042a --package pq100 design.bit

The input is MakeBits's `.bit`, or the raw bytes in either bit order,
with anything before the header.  The header, length count, every
frame's start and stop bits and the postamble are checked.  A bit that
is on that the tables do not explain is always reported: in the JSON's
`unexplained` and `messages`, on standard error, and by the exit status,
2 (1 is a file that is not a sound bitstream).

`xc3000-tools encode` makes the bitstream again from the JSON alone, byte
for byte, or another if the JSON is changed:

    cargo run --release --bin xc3000-tools -- encode design.json design.bit

The JSON names the commit the decoder was built from, and so does
`xc3000-decode --version`.  To install one commit's:

    cargo install --locked --git https://github.com/charlieh0tel/xc3000-tools --rev COMMIT

## Building from Verilog

A design is two files: structural Verilog, which is what the blocks do
and how they are joined, and a routing file, which is the connections
that join them.  To make them from a bitstream:

    xc3000-decode design.bit > design.json
    xc3000-tools verilog design.json --module design --routing design.routing.json > design.v

To build the bitstream, which needs [Yosys](https://yosyshq.net/yosys/)
to read the Verilog (0.33 and 0.52 are known to do):

    xc3000-tools build design.v design.routing.json design.bit

Unchanged, that is the first bitstream, byte for byte.  A change to what a
block does, such as a function's table, changes that block's bits.  What
is built is decoded and compared with the Verilog, so a connection
changed in the Verilog alone, or in the routing alone, is refused, by the
names of its pins, and nothing is written.

A changed connection is routed by XACT's APR, which puts the new routing
in a file of its own:

    export XACT_TREE=/path/to/XACT
    xc3000-tools reroute design.v design.routing.json new.routing.json design.bit

`design.v` is the changed Verilog, and `design.routing.json` its routing
before the change.  This needs an XACT 6.0.1 tree ("Deriving the tables")
and DOSBox-X, and an XC3042.  Every net whose pins did not change keeps
its routing.  From then on `build` needs neither, with the new routing
file.

The Verilog instantiates models of the part's blocks, for a simulator:

    xc3000-tools models > xc3000.v

## The tables' source

Every bit's meaning was derived from the output of XACT 6.0.1, Xilinx's
own software, with nothing taken from any other decoder: `DESIGN.md`.

## Deriving the tables

`tables/` is generated.  To make it again needs DOSBox-X, Python 3 and
an XACT 6.0.1 tree, the `XACT` directory of the CD "XACT_STEP_960628",
which is Xilinx's and is not here.  `derive/fetch.sh` downloads the CD
from archive.org into `target/xact/` and prints where its trees are:

    export XACT_TREE=/path/to/XACT
    derive/all.sh XC3042
    derive/all.sh XC3042A
    python3 -I derive/block_order.py

XACT runs only inside DOSBox-X, on a read-only mount, four sessions at
once (`XACT_JOBS`).  A part takes about an hour.  The work is left in
`target/derive/`, and a step whose designs have not changed uses what is
there.

## Testing

`cargo test` needs Yosys, and no XACT.  `tests/designs/` has designs written for
this, as XACT routed them, and the bitstreams it made of them;
`derive/build_designs.py` builds those that are drawn at random, and
`derive/build_written.py` those written by hand, whose sources are in
`derive/designs/`.  A bitstream built again differs in its header's date
alone.
Xilinx's own designs, from the CD's `XAPP` directory, can be checked too,
and stay in `target/`:

    XAPP_TREE=/path/to/XAPP derive/build_xapp.py
    ROUTED_DESIGNS=target/derive/xapp cargo test --test routed -- --ignored

Routing with XACT is checked by hand:

    cargo test --test reroute -- --ignored

A bitstream whose design is lost is checked by having XACT build the
decode again, which must give the same bits:

    python3 -I derive/rebuild.py design.json design.bit

## Earlier work

Ken Shirriff reverse-engineered the XC2064, the first FPGA, and wrote a
viewer for its bitstreams (<https://github.com/shirriff/xc2064>);
Arisotura's XC3000 viewer (<https://github.com/Arisotura/xc3000>) builds
on it, and decoded this family years before this did.  Nothing here is
taken from either, but they showed that it could be done.

## License

GPL-3.0-only.  Xilinx and XACT are trademarks of their owner, which has
nothing to do with this project.
