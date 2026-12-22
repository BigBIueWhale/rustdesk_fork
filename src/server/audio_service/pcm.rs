use std::io;

pub(super) fn decode<'a>(data: &[u8], samples: &'a mut Vec<f32>) -> io::Result<&'a [f32]> {
    if data.len() % 4 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "captured PCM contains an incomplete float sample",
        ));
    }
    let additional = (data.len() / 4).saturating_sub(samples.len());
    samples.try_reserve_exact(additional).map_err(|error| {
        io::Error::new(io::ErrorKind::Other, format!("PCM sample allocation failed: {error}"))
    })?;
    samples.clear();
    samples.extend(data.chunks_exact(4).map(|bytes| {
        f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }));
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn recorded_sound_keeps_every_bit_wherever_it_begins() {
        let bits = [0u32, 0x8000_0000, 0x3e80_0000, 0xbf00_0000, 1, 0x7f80_0000, 0xff80_0000, 0x7fc1_2345];
        let bytes = bits.map(u32::to_ne_bytes).concat();
        let mut samples = vec![123.];
        for offset in 0..4 {
            let mut data = vec![0; offset];
            data.extend_from_slice(&bytes);
            let decoded = decode(&data[offset..], &mut samples).unwrap();
            assert_eq!(decoded.iter().map(|sample| sample.to_bits()).collect::<Vec<_>>(), bits);
        }
        assert!(decode(&[], &mut samples).unwrap().is_empty());
        for more in 1..4 {
            samples = vec![0.5];
            assert_eq!(decode(&bytes[..4 + more], &mut samples).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(samples, [0.5]);
        }
    }
}
