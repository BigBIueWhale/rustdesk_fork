use std::{borrow::Cow, io, io::Read};

pub(super) const SIZE: usize = 128 * 1024;

pub(super) fn decode(data: &[u8], compressed: bool) -> io::Result<Cow<'_, [u8]>> {
    if data.len() > SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file block exceeds the 128 KiB limit"));
    }
    if !compressed {
        return Ok(Cow::Borrowed(data));
    }
    let mut decoder = crate::compress::decoder_with_window_limit(data, SIZE.ilog2())?;
    // One extra byte distinguishes a complete block from excessive decoded output.
    // A fixed buffer also avoids read_to_end's capacity growth on hostile input.
    let mut output = Vec::new();
    output.try_reserve_exact(SIZE + 1)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    output.resize(SIZE + 1, 0);
    let mut length = 0;
    loop {
        let count = decoder.read(&mut output[length..])?;
        if count == 0 {
            output.truncate(length);
            return Ok(Cow::Owned(output));
        }
        length += count;
        if length > SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "decompressed output exceeds limit"));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::compress::{compress, try_decompress_with_limit};
    use std::{alloc::{GlobalAlloc, Layout, System}, cell::Cell, process::Command};

    thread_local! {
        static OUTPUT_ALLOCATION: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
        static EXACT_ALLOCATION: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static REFUSE_ALL_ALLOCATIONS: Cell<bool> = const { Cell::new(false) };
        static DECODER_INPUT_ALLOCATION: Cell<(usize, usize, bool)> = const { Cell::new((0, 0, false)) };
        static SHARED_OUTPUT_ALLOCATION: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static SHARED_OUTPUT_BUDGET: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    }

    struct OutputAllocator;

    pub(crate) fn fail_next_exact_allocation(size: usize) {
        assert!(size > 0);
        EXACT_ALLOCATION.with(|state| state.set((size, 0)));
    }

    pub(crate) fn exact_allocation_failure_state() -> (usize, usize) {
        EXACT_ALLOCATION.with(Cell::get)
    }

    pub(crate) fn with_allocations_refused<T>(action: impl FnOnce() -> T) -> T {
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                REFUSE_ALL_ALLOCATIONS.with(|state| state.set(false));
            }
        }
        assert!(!REFUSE_ALL_ALLOCATIONS.with(|state| state.replace(true)));
        let restore = Restore;
        let result = action();
        drop(restore);
        result
    }

    fn refuse_allocation(size: usize) -> bool {
        if SHARED_OUTPUT_BUDGET.try_with(|state| {
            let (limit, peak, refusals) = state.get();
            if limit == 0 { return false; }
            let refused = size > limit;
            state.set((limit, peak.max(size), refusals + usize::from(refused)));
            refused
        }).unwrap_or(false) {
            return true;
        }
        if SHARED_OUTPUT_ALLOCATION.try_with(|state| {
            let (target, count) = state.get();
            if target == 0 {
                return false;
            }
            state.set((target, count + 1));
            count + 1 == target
        }).unwrap_or(false) {
            return true;
        }
        if DECODER_INPUT_ALLOCATION.try_with(|state| {
            let (target, count, refuse) = state.get();
            if target != 0 && target == size {
                state.set((target, count + 1, refuse));
                refuse
            } else {
                false
            }
        }).unwrap_or(false) {
            return true;
        }
        if REFUSE_ALL_ALLOCATIONS.try_with(Cell::get).unwrap_or(false) {
            return true;
        }
        size == SIZE + 1 && OUTPUT_ALLOCATION.try_with(|state| {
            let (armed, refusals) = state.get();
            if armed {
                state.set((false, refusals + 1));
            }
            armed
        }).unwrap_or(false) || EXACT_ALLOCATION.try_with(|state| {
            let (target, refusals) = state.get();
            if target != 0 && target == size {
                state.set((0, refusals + 1));
                true
            } else {
                false
            }
        }).unwrap_or(false)
    }

    thread_local! {
        /// What this thread has allocated since `peak_memory` began, and the most of it at one time.
        static MEMORY: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
    }

    fn count_memory(change: isize) {
        MEMORY.try_with(|memory| {
            if let Some((now, peak)) = memory.get() {
                memory.set(Some((now + change, peak.max(now + change))));
            }
        }).ok();
    }

    /// The most memory that `action` has at one time.
    pub(crate) fn peak_memory<T>(action: impl FnOnce() -> T) -> (T, usize) {
        MEMORY.with(|memory| memory.set(Some((0, 0))));
        let result = action();
        let (_, peak) = MEMORY.with(Cell::take).unwrap();
        (result, peak as usize)
    }

    unsafe impl GlobalAlloc for OutputAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if refuse_allocation(layout.size()) {
                std::ptr::null_mut()
            } else {
                count_memory(layout.size() as isize);
                System.alloc(layout)
            }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if refuse_allocation(layout.size()) {
                std::ptr::null_mut()
            } else {
                count_memory(layout.size() as isize);
                System.alloc_zeroed(layout)
            }
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            if refuse_allocation(size) {
                std::ptr::null_mut()
            } else {
                count_memory(size as isize - layout.size() as isize);
                System.realloc(pointer, layout, size)
            }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            count_memory(-(layout.size() as isize));
            System.dealloc(pointer, layout)
        }
    }

    #[global_allocator]
    static OUTPUT_ALLOCATOR: OutputAllocator = OutputAllocator;

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_decompression_allocation_refusal_preserves_retry() {
        use std::os::unix::process::ExitStatusExt;

        fn observe<T>(target: usize, action: impl FnOnce() -> T) -> (T, usize) {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    SHARED_OUTPUT_ALLOCATION.with(|state| state.set((0, 0)));
                }
            }
            SHARED_OUTPUT_ALLOCATION.with(|state| {
                assert_eq!(state.get(), (0, 0));
                state.set((target, 0));
            });
            let reset = Reset;
            let result = action();
            let count = SHARED_OUTPUT_ALLOCATION.with(|state| state.get().1);
            drop(reset);
            (result, count)
        }

        fn decode_shared(path: &str, input: &[u8], limit: usize) -> io::Result<Vec<u8>> {
            match path {
                "default" => crate::compress::try_decompress(input),
                "limited" => try_decompress_with_limit(input, limit),
                _ => panic!("unknown shared decoder path"),
            }
        }

        if let Ok(case) = std::env::var("RD_FILE_BLOCK_ALLOC_SHARED_CASE") {
            if case == "probe" {
                observe(1, || std::hint::black_box(Vec::<u8>::with_capacity(64)));
                panic!("positive allocation-refusal probe did not abort");
            }
            let (path, target) = case.split_once(':').unwrap();
            let target: usize = target.parse().unwrap();
            assert!((1..=4).contains(&target));
            let input = vec![0x5a; SIZE];
            let encoded = compress(&input).unwrap();
            let original = encoded.clone();
            let (result, allocations) = observe(target, || decode_shared(path, &encoded, input.len()));
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::OutOfMemory);
            assert_eq!(allocations, target);
            assert_eq!(decode_shared(path, &encoded, input.len()).unwrap(), input);
            assert_eq!(encoded, original);
            assert_eq!(try_decompress_with_limit(&encoded, input.len() - 1).unwrap_err().kind(),
                io::ErrorKind::InvalidData);
            println!("SHARED_DECODE_ALLOC_CASE=observed path={path} fail_at={target} allocations={allocations} error=OutOfMemory retry_exact=true input_preserved=true limit_preserved=true");
            return;
        }

        for path in ["default", "limited"] {
            for size in [0, 1, 8192, 8193, SIZE] {
                let input = vec![0x5a; size];
                let encoded = compress(&input).unwrap();
                assert_eq!(decode_shared(path, &encoded, size).unwrap(), input);
            }
        }
        println!("SHARED_DECODE_ALLOC_CONTROL=pass paths=2 sizes=5 exact=true");
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        let run = |case: &str| Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("RD_FILE_BLOCK_ALLOC_SHARED_CASE", case)
            .output().unwrap();
        let probe = run("probe");
        let probe_ok = probe.status.signal() == Some(6)
            && String::from_utf8_lossy(&probe.stderr).contains("memory allocation of");
        println!("SHARED_DECODE_ALLOC_PROBE=observed signal={:?} passed={probe_ok}", probe.status.signal());
        let mut all_ok = probe_ok;
        for path in ["default", "limited"] {
            for target in 1..=4 {
                let output = run(&format!("{path}:{target}"));
                let records: Vec<_> = String::from_utf8_lossy(&output.stdout).lines()
                    .filter_map(|line| line.split_once("SHARED_DECODE_ALLOC_CASE=")
                        .map(|(_, value)| value.to_owned())).collect();
                for record in &records { println!("SHARED_DECODE_ALLOC_CASE={record}"); }
                let expected = format!("observed path={path} fail_at={target} allocations={target} error=OutOfMemory retry_exact=true input_preserved=true limit_preserved=true");
                let correct = output.status.success() && records == [expected];
                print!("{}", String::from_utf8_lossy(&output.stderr));
                println!("SHARED_DECODE_ALLOC_CHILD=observed path={path} fail_at={target} success={} signal={:?} correct={correct}",
                    output.status.success(), output.status.signal());
                all_ok &= correct;
            }
        }
        fn with_output_budget<T>(limit: usize, action: impl FnOnce() -> T) -> (T, usize, usize) {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    SHARED_OUTPUT_BUDGET.with(|state| state.set((0, 0, 0)));
                }
            }
            SHARED_OUTPUT_BUDGET.with(|state| {
                assert_eq!(state.get(), (0, 0, 0));
                state.set((limit, 0, 0));
            });
            let reset = Reset;
            let result = action();
            let (_, peak, refusals) = SHARED_OUTPUT_BUDGET.with(Cell::get);
            drop(reset);
            (result, peak, refusals)
        }

        let mut budget_cases = 0;
        for (path, limit) in [("limited", 8192), ("limited", 8193),
                              ("limited", SIZE - 1), ("limited", SIZE),
                              ("limited", SIZE + 1), ("default", 64 * 1024 * 1024)] {
            let input = vec![0x5a; limit + 1];
            let exact = compress(&input[..limit]).unwrap();
            let over = compress(&input).unwrap();
            let mut concatenated = exact.clone();
            concatenated.extend(compress(b"Z").unwrap());
            for (kind, encoded) in [("exact", &exact), ("over", &over),
                                     ("concatenated", &concatenated)] {
                let original = encoded.clone();
                let (result, peak, refusals) = with_output_budget(limit,
                    || decode_shared(path, encoded, limit));
                let outcome = if kind == "exact" {
                    result.as_ref().map(|bytes| bytes == &input[..limit]).unwrap_or(false)
                } else {
                    matches!(result.as_ref(), Err(err) if err.kind() == io::ErrorKind::InvalidData)
                };
                let retry = decode_shared(path, &exact, limit).unwrap() == input[..limit];
                let correct = outcome && peak <= limit && refusals == 0 && retry
                    && encoded == &original;
                println!("SHARED_DECODE_ALLOC_BUDGET_CASE=observed path={path} kind={kind} limit={limit} peak_request={peak} refusals={refusals} error={:?} outcome={outcome} retry_exact={retry} correct={correct}",
                    result.as_ref().err().map(io::Error::kind));
                all_ok &= correct;
                budget_cases += 1;
            }
        }
        assert_eq!(budget_cases, 18);
        assert!(all_ok, "shared decoder must respect its allocation budget and preserve exact retry");
        println!("SHARED_DECODE_ALLOC_BUDGET=pass cases=18 exact=6 oversized=6 concatenated=6 requests=bounded retries=exact");
        println!("SHARED_DECODE_ALLOC=pass paths=2 refusal_points=4 refusals=8 controls=10 probe=SIGABRT children=joined");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn slice_decoding_uses_existing_input_storage() {
        use std::os::unix::process::ExitStatusExt;

        fn observe<T>(refuse: bool, action: impl FnOnce() -> T) -> (T, usize) {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    DECODER_INPUT_ALLOCATION.with(|state| state.set((0, 0, false)));
                }
            }
            let target = zstd::zstd_safe::DCtx::in_size();
            assert!(target > SIZE + 1);
            DECODER_INPUT_ALLOCATION.with(|state| {
                assert_eq!(state.get(), (0, 0, false));
                state.set((target, 0, refuse));
            });
            let reset = Reset;
            let result = action();
            let count = DECODER_INPUT_ALLOCATION.with(|state| state.get().1);
            drop(reset);
            (result, count)
        }

        if let Ok(case) = std::env::var("RD_FILE_BLOCK_ALLOC_INPUT_CASE") {
            if case == "probe" {
                observe(true, || std::hint::black_box(
                    Vec::<u8>::with_capacity(zstd::zstd_safe::DCtx::in_size())
                ));
                panic!("positive allocation-refusal probe did not abort");
            }
            let mut fields = case.split(':');
            let mode = fields.next().unwrap();
            let path = fields.next().unwrap();
            let size: usize = fields.next().unwrap().parse().unwrap();
            assert!(fields.next().is_none());
            assert!(matches!(mode, "count" | "refuse"));
            assert!(matches!(path, "shared" | "file"));
            assert!([0, 1, SIZE].contains(&size));
            let input = vec![0x5a; size];
            let encoded = compress(&input).unwrap();
            let original = encoded.clone();
            let (results, allocations) = observe(mode == "refuse", || {
                let decode_once = || match path {
                    "shared" => try_decompress_with_limit(&encoded, size),
                    _ => decode(&encoded, true).map(Cow::into_owned),
                };
                (decode_once(), decode_once())
            });
            assert_eq!(results.0.unwrap(), input);
            assert_eq!(results.1.unwrap(), input);
            assert_eq!(encoded, original);
            println!("DECOMPRESSION_INPUT_CASE=observed mode={mode} path={path} bytes={size} reads=2 input_allocations={allocations} exact=true");
            return;
        }

        let thread = std::thread::current();
        let name = thread.name().unwrap();
        let run = |case: &str| Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("RD_FILE_BLOCK_ALLOC_INPUT_CASE", case)
            .output().unwrap();
        let probe = run("probe");
        let probe_ok = probe.status.signal() == Some(6)
            && String::from_utf8_lossy(&probe.stderr).contains("memory allocation of");
        println!("DECOMPRESSION_INPUT_PROBE=observed bytes={} signal={:?} passed={probe_ok}",
            zstd::zstd_safe::DCtx::in_size(), probe.status.signal());
        let mut all_ok = probe_ok;
        for mode in ["count", "refuse"] {
            for path in ["shared", "file"] {
                for size in [0, 1, SIZE] {
                    let output = run(&format!("{mode}:{path}:{size}"));
                    let mut records = 0;
                    for line in String::from_utf8_lossy(&output.stdout).lines() {
                        if let Some((_, observation)) = line.split_once("DECOMPRESSION_INPUT_CASE=") {
                            println!("DECOMPRESSION_INPUT_CASE={observation}");
                            records += 1;
                            all_ok &= observation.contains(" input_allocations=0 exact=true");
                        }
                    }
                    print!("{}", String::from_utf8_lossy(&output.stderr));
                    println!("DECOMPRESSION_INPUT_CHILD=observed mode={mode} path={path} bytes={size} success={} signal={:?}",
                        output.status.success(), output.status.signal());
                    all_ok &= output.status.success() && records == 1;
                }
            }
        }
        assert!(all_ok, "slice decoding must use its existing input storage");
        println!("DECOMPRESSION_INPUT=pass paths=2 sizes=3 healthy=6 refused=6 probe=SIGABRT children=joined");
    }

    #[test]
    fn allocation_refusal_returns_error_and_preserves_retry() {
        if !matches!(std::env::var("RD_FILE_BLOCK_ALLOC_CHILD").as_deref(), Ok("1")) {
            let thread = std::thread::current();
            let name = thread.name().expect("native test name");
            let output = Command::new(std::env::current_exe().expect("native test artifact"))
                .args(["--exact", name, "--nocapture", "--test-threads=1"])
                .env("RD_FILE_BLOCK_ALLOC_CHILD", "1")
                .output().expect("join allocation child");
            assert!(output.status.success(), "allocation child {:?}: {}{}",
                output.status, String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains(
                "FILE_BLOCK_ALLOCATION=pass cases=3 refusals=3 raw=borrowed retries=exact"));
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.contains(
                "FILE_COMPRESSION_ALLOCATION=pass cases=3 refusals=3 retries=exact wire=unchanged"));
            for line in stdout.lines() {
                if let Some((_, message)) = line.split_once("FILE_COMPRESSION_") {
                    println!("FILE_COMPRESSION_{message}");
                }
            }
            return;
        }

        for size in [0, 1, SIZE] {
            let input = vec![0x5a; size];
            let encoded = compress(&input).expect("production compression before fault");
            let reference = zstd::bulk::compress(&input, crate::config::COMPRESS_LEVEL)
                .expect("unchanged upstream compression control");
            assert_eq!(encoded, reference);
            let bound = zstd::zstd_safe::compress_bound(size);
            assert!(bound > 0);
            fail_next_exact_allocation(bound);
            let error = compress(&input).expect_err("refused compressed output is fallible");
            assert_eq!(error.kind(), io::ErrorKind::OutOfMemory);
            assert_eq!(exact_allocation_failure_state(), (0, 1));
            assert_eq!(compress(&input).expect("same-context compression retry"), reference);
            println!("FILE_COMPRESSION_CASE=pass bytes={size} allocation={bound} error=OutOfMemory retry=exact wire=unchanged");
            assert_eq!(decode(&encoded, true).unwrap().as_ref(), input);
            OUTPUT_ALLOCATION.with(|state| state.set((true, 0)));
            let raw = decode(&input, false).expect("raw input needs no output allocation");
            assert!(matches!(raw, Cow::Borrowed(_)));
            assert_eq!(raw.as_ptr(), input.as_ptr());
            assert_eq!(raw.as_ref(), input);
            OUTPUT_ALLOCATION.with(|state| assert_eq!(state.get(), (true, 0)));
            let error = decode(&encoded, true).expect_err("refused output allocation is fallible");
            assert_eq!(error.kind(), io::ErrorKind::OutOfMemory);
            OUTPUT_ALLOCATION.with(|state| assert_eq!(state.get(), (false, 1)));
            assert_eq!(decode(&encoded, true).expect("retry after one refusal").as_ref(), input);
        }
        println!("FILE_BLOCK_ALLOCATION=pass cases=3 refusals=3 raw=borrowed retries=exact");
        println!("FILE_COMPRESSION_ALLOCATION=pass cases=3 refusals=3 retries=exact wire=unchanged");
    }

    #[test]
    fn raw_blocks_borrow_exact_input_and_refuse_excess() {
        for size in [0, 1, 128 * 1024] {
            let input = vec![0x5a; size];
            let decoded = decode(&input, false).expect("admit exact raw input");
            assert!(matches!(decoded, Cow::Borrowed(_)));
            assert_eq!(decoded.as_ptr(), input.as_ptr());
            assert_eq!(decoded.as_ref(), input);
        }
        let oversized = vec![0x5a; 128 * 1024 + 1];
        for compressed in [false, true] {
            let error = decode(&oversized, compressed).expect_err("refuse input before decoding");
            assert!(error.to_string().contains("file block exceeds"));
        }
    }

    #[test]
    fn production_compressor_roundtrips_exact_block_boundaries() {
        for size in [0, 1, 1023, 1024, 128 * 1024 - 1, 128 * 1024] {
            let input = vec![0x5a; size];
            let encoded = compress(&input).expect("use actual production compressor");
            assert!(encoded.len() <= SIZE);
            assert_eq!(decode(&encoded, true).expect("decode actual emitted content").as_ref(), input);
        }
    }

    #[test]
    fn compressed_outputs_own_only_wire_bytes() {
        let mut excess = 0;
        for (size, mixed) in [(0, false), (1, false), (SIZE, false),
                              (4 * 1024 * 1024, false), (SIZE, true)] {
            let mut random = 0x1234_5678u32;
            let input: Vec<u8> = (0..size).map(|_| {
                if mixed {
                    random ^= random << 13;
                    random ^= random >> 17;
                    random ^= random << 5;
                    random as u8
                } else { 0x5a }
            }).collect();
            let encoded = compress(&input).unwrap();
            let reference = zstd::bulk::compress(&input, crate::config::COMPRESS_LEVEL).unwrap();
            assert_eq!(encoded, reference);
            assert_eq!(try_decompress_with_limit(&encoded, input.len()).unwrap(), input);
            let packed = encoded.capacity() == encoded.len();
            excess += usize::from(!packed);
            println!("FILE_COMPRESSION_STORAGE_CASE=observed bytes={size} mixed={mixed} wire_bytes={} capacity={} packed={packed} wire_exact=true decode_exact=true", encoded.len(), encoded.capacity());
        }
        assert_eq!(excess, 0, "returned compressed output must not retain its worst-case workspace");
        println!("FILE_COMPRESSION_STORAGE=pass cases=5 capacity=wire wire=unchanged decode=exact");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn compression_packing_allocation_refusal_preserves_retry() {
        use std::os::unix::process::ExitStatusExt;
        if let Ok(size) = std::env::var("RD_FILE_BLOCK_ALLOC_PACKING_CASE") {
            let size: usize = size.parse().unwrap();
            assert!([0, 1, SIZE].contains(&size));
            let input = vec![0x5a; size];
            let reference = zstd::bulk::compress(&input, crate::config::COMPRESS_LEVEL).unwrap();
            let target = reference.len();
            assert!(target > 0 && target < zstd::zstd_safe::compress_bound(size));
            fail_next_exact_allocation(target);
            let outcome = compress(&input);
            // Disarm even on the old successful path before assertions or diagnostic allocation.
            let (remaining, refusals) = EXACT_ALLOCATION.with(|state| state.replace((0, 0)));
            let kind = outcome.as_ref().err().map(io::Error::kind);
            let retry = compress(&input).unwrap();
            let exact = retry == reference;
            let packed = retry.capacity() == retry.len();
            let unchanged = input.iter().all(|byte| *byte == 0x5a);
            println!("FILE_COMPRESSION_PACKING_CASE=observed bytes={size} target={target} refusals={refusals} error={kind:?} retry_exact={exact} capacity_exact={packed} input_unchanged={unchanged}");
            assert_eq!(kind, Some(io::ErrorKind::OutOfMemory));
            assert_eq!((remaining, refusals), (0, 1));
            assert!(exact && packed && unchanged);
            return;
        }
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        let mut passed = 0;
        for size in [0, 1, SIZE] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture", "--test-threads=1"])
                .env("RD_FILE_BLOCK_ALLOC_PACKING_CASE", size.to_string())
                .output().unwrap();
            let mut records = 0;
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some((_, record)) = line.split_once("FILE_COMPRESSION_PACKING_CASE=") {
                    println!("FILE_COMPRESSION_PACKING_CASE={record}");
                    records += 1;
                }
            }
            print!("{}", String::from_utf8_lossy(&output.stderr));
            println!("FILE_COMPRESSION_PACKING_CHILD=observed bytes={size} success={} signal={:?}", output.status.success(), output.status.signal());
            passed += usize::from(output.status.success() && records == 1);
        }
        assert_eq!(passed, 3, "packing refusal must remain fallible and preserve the compressor's next call");
        println!("FILE_COMPRESSION_PACKING=pass cases=3 refusals=3 retries=exact capacity=wire children=joined");
    }


    #[test]
    fn concatenated_frames_obey_one_total_output_limit() {
        let input = vec![0x5a; 128 * 1024];
        let mut encoded = compress(&input).expect("encode exact boundary");
        encoded.extend(compress(b"Z").expect("encode extra decoded byte"));
        let error = decode(&encoded, true).expect_err("refuse excess across frames");
        assert!(error.to_string().contains("decompressed output exceeds limit"));
        assert_eq!(try_decompress_with_limit(&encoded, SIZE + 1).expect("positive codec control").len(), SIZE + 1);
    }

    fn raw_frame(window_log: u8) -> Vec<u8> {
        // RFC 8878: no content-size field, explicit window, one final raw block of three bytes.
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, (window_log - 10) << 3, 25, 0, 0];
        frame.extend_from_slice(b"abc");
        frame
    }

    #[test]
    fn small_output_cannot_authorize_a_larger_history_window() {
        let allowed = raw_frame(17);
        assert_eq!(decode(&allowed, true).expect("exact window boundary").as_ref(), b"abc");
        for window_log in [18, 23, 27] {
            let refused = raw_frame(window_log);
            if window_log <= 26 {
                assert_eq!(try_decompress_with_limit(&refused, SIZE).expect("shared decoder control"), b"abc");
            } else {
                assert!(try_decompress_with_limit(&refused, SIZE).is_err());
            }
            assert!(decode(&refused, true).is_err(), "refuse excessive window {window_log}");
            let mut concatenated = allowed.clone();
            concatenated.extend(refused);
            assert!(decode(&concatenated, true).is_err(), "window bound must survive a frame boundary");
        }
    }

    #[test]
    fn malformed_and_truncated_frames_refuse() {
        assert!(decode(b"not a zstd frame", true).is_err());
        let mut encoded = compress(b"complete payload").expect("encode real content");
        assert!(encoded.pop().is_some());
        assert!(decode(&encoded, true).is_err());
    }
}
