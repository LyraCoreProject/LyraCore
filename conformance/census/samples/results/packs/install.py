"""Install only on a disposable future recorder or native test checkout, after staging fixtures."""
import argparse
from pathlib import Path
import shutil
import subprocess

HERE = Path(__file__).resolve().parent


def wire(root):
    patch = ["git", "apply", str(HERE / "reference.patch")]
    subprocess.run([*patch, "--check"], cwd=root, check=True)
    shutil.copyfile(HERE / "active_mover.rs", root / "src/active_mover.rs")
    subprocess.run(patch, cwd=root, check=True)


def core(root):
    path = root / "module/tests/conformance/transport.rs"
    source = path.read_text()
    marker = """            for packet in packets {
                self.pending
                    .push_back((packet.opcode, decoder_body(packet.opcode, packet.body)?));
            }"""
    if source.count(marker) != 1:
        raise ValueError("check transport capture loop before installing active mover")
    # Queue the entire incoming batch before sending. The nested capture may append replies.
    replacement = """            let mut arrivals = 0;
            for packet in packets {
                let opcode = packet.opcode;
                let body = decoder_body(opcode, packet.body)?;
                if matches!(opcode, 0x00a9 | 0x01f6) {
                    use wire_client::decode::Field;
                    let update = Observation::opening(opcode, &body);
                    if matches!(update.packet.fields.get("objects"), Some(Field::List(objects))
                        if objects.iter().any(|o| matches!(o, Field::Object(fields)
                            if matches!(fields.get("kind"), Some(Field::Unsigned(2 | 3)))
                                && fields.get("guid") == Some(&Field::Guid(self.guid))))) {
                        arrivals += 1;
                    }
                }
                self.pending.push_back((opcode, body));
            }
            for _ in 0..arrivals {
                let (opcode, body) = active_mover(self.guid);
                Transport::send(self, u32::from(opcode), &body)?;
                ensure!(!self.ended, "active mover request ended the session");
            }"""
    path.write_text(source.replace(marker, replacement) + "\n" + (HERE / "active_mover.rs").read_text())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("side", choices=["wire", "core"])
    parser.add_argument("checkout", type=Path)
    args = parser.parse_args()
    {"wire": wire, "core": core}[args.side](args.checkout.resolve())
