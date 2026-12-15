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
    shutil.copyfile(HERE / "movement.rs", root / "src/movement.rs")
    subprocess.run(patch, cwd=root, check=True)
    decoder = root / "src/decode.rs"
    text = decoder.read_text()
    decoder.write_text(text.replace("0x00e2 | 0x00e6 =>", "0x00e2 | 0x00e4 | 0x00e6 =>"))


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
    replacement = """            let mut answers = Vec::new();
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
                        let (opcode, body) = active_mover(self.guid);
                        answers.push((u32::from(opcode), body.to_vec()));
                    }
                }
                let now = self.now().as_millis() as u32;
                if let Some(reply) = self.mover.receive(self.guid, opcode, &body, now)? {
                    answers.push(reply);
                }
                self.pending.push_back((opcode, body));
            }
            for (opcode, body) in answers {
                Transport::send(self, opcode, &body)?;
                ensure!(!self.ended, "movement request ended the session");
            }"""
    send = "    fn send(&mut self, opcode: u32, body: &[u8]) -> Result<()> {"
    if source.count(send) != 1 or "pub struct OperatorTransport {" not in source:
        raise ValueError("check transport send path before installing movement")
    source = source.replace("pub struct OperatorTransport {",
                            "pub struct OperatorTransport {\n    mover: movement::Mover,", 1)
    source = source.replace("            virtual_micros: 0,",
                            "            mover: Default::default(),\n            virtual_micros: 0,", 1)
    source = source.replace(send, send + """
        if !self.mover.outgoing(opcode, body)? {
            return Ok(());
        }""")
    movement = (HERE / "movement.rs").read_text()
    path.write_text(source.replace(marker, replacement) + "\n" + (HERE / "active_mover.rs").read_text()
                    + "\nmod movement {\n" + movement + "}\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("side", choices=["wire", "core"])
    parser.add_argument("checkout", type=Path)
    args = parser.parse_args()
    {"wire": wire, "core": core}[args.side](args.checkout.resolve())
