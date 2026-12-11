//! Write commands in the Redis protocol (RESP) format that `redis-cli --pipe` reads.

use std::io::{self, Write};

pub fn write_command<W: Write, S: AsRef<str>>(out: &mut W, args: &[S]) -> io::Result<()> {
    write!(out, "*{}\r\n", args.len())?;

    for arg in args {
        let arg = arg.as_ref();

        write!(out, "${}\r\n", arg.len())?;
        out.write_all(arg.as_bytes())?;
        out.write_all(b"\r\n")?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_each_argument_as_a_bulk_string() {
        let mut out = vec![];

        write_command(&mut out, &["RDCL.CAL_SET", "cal-é"]).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "*2\r\n$12\r\nRDCL.CAL_SET\r\n$6\r\ncal-é\r\n"
        );
    }
}
