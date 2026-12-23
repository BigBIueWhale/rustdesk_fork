pub(crate) const BUF_SIZE: usize = 4096;

pub(crate) fn decompress(compressed: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    use brotli::{reader::StandardAlloc, BrotliDecompressStream, BrotliResult, BrotliState};

    let mut state = BrotliState::new(
        StandardAlloc::default(),
        StandardAlloc::default(),
        StandardAlloc::default(),
    );
    let mut available_in = compressed.len();
    let mut input_offset = 0;
    let mut total_out = 0;
    let mut content = Vec::new();
    loop {
        let previous = (input_offset, total_out);
        let remaining = limit - content.len();
        let mut output = [0; BUF_SIZE];
        let mut available_out = BUF_SIZE.min(remaining.saturating_add(1));
        let mut output_offset = 0;
        let result = BrotliDecompressStream(
            &mut available_in,
            &mut input_offset,
            compressed,
            &mut available_out,
            &mut output_offset,
            &mut output,
            &mut total_out,
            &mut state,
        );
        if output_offset > remaining {
            return Err("embedded installer exceeds its decompressed size limit".to_owned());
        }
        let needed = content.len() + output_offset;
        if needed > content.capacity() {
            let capacity = content.capacity().saturating_mul(2).max(needed).min(limit);
            content
                .try_reserve_exact(capacity - content.len())
                .map_err(|_| "cannot reserve embedded installer output".to_owned())?;
        }
        content.extend_from_slice(&output[..output_offset]);
        match result {
            BrotliResult::ResultSuccess => {
                if available_in != 0 || input_offset != compressed.len() {
                    return Err("trailing compressed installer data".to_owned());
                }
                return Ok(content);
            }
            BrotliResult::NeedsMoreOutput if previous != (input_offset, total_out) => {}
            _ => return Err("invalid or truncated compressed installer".to_owned()),
        }
    }
}
