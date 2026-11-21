use std::{
    mem::size_of,
    panic::catch_unwind,
    ptr::{self, NonNull},
    slice,
};
use zeph_gameplay::{
    ABI_VERSION, ApiV1, Command, Input, Logic, MAX_STATE_BYTES, MOVE_CAPABILITY, STATUS_ERROR,
    STATUS_OK,
};

fn status(callback: impl FnOnce() -> Result<(), ()> + std::panic::UnwindSafe) -> i32 {
    match catch_unwind(callback) {
        Ok(Ok(())) => STATUS_OK,
        _ => STATUS_ERROR,
    }
}

fn instance(handle: u64) -> Result<NonNull<Logic>, ()> {
    let address = usize::try_from(handle).map_err(|_| ())?;
    NonNull::new(address as *mut Logic).ok_or(())
}

unsafe extern "C" fn create(out: *mut u64) -> i32 {
    status(|| {
        if out.is_null() || !out.is_aligned() {
            return Err(());
        }
        let speed = if cfg!(feature = "fast") { 3 } else { 1 };
        let handle = Box::into_raw(Box::new(Logic::new(speed))) as usize as u64;
        unsafe { out.write(handle) };
        Ok(())
    })
}

unsafe extern "C" fn destroy(handle: u64) {
    status(|| {
        let instance = instance(handle)?;
        unsafe { drop(Box::from_raw(instance.as_ptr())) };
        Ok(())
    });
}

unsafe extern "C" fn step(
    handle: u64,
    input: Input,
    out: *mut Command,
    capacity: u32,
    written: *mut u32,
) -> i32 {
    status(|| {
        if capacity == 0
            || out.is_null()
            || !out.is_aligned()
            || written.is_null()
            || !written.is_aligned()
        {
            return Err(());
        }
        let mut instance = instance(handle)?;
        let mut command = unsafe { instance.as_mut() }.step(input).map_err(|_| ())?;
        if cfg!(feature = "invalid-command") {
            command.op = u32::MAX;
        }
        unsafe {
            out.write(command);
            written.write(1);
        }
        Ok(())
    })
}

unsafe extern "C" fn save(handle: u64, out: *mut u8, capacity: u32, written: *mut u32) -> i32 {
    status(|| {
        if out.is_null() || written.is_null() || !written.is_aligned() {
            return Err(());
        }
        let instance = instance(handle)?;
        let mut buffer = [0; MAX_STATE_BYTES];
        let bytes = unsafe { instance.as_ref() }
            .save(&mut buffer)
            .map_err(|_| ())?;
        if bytes > capacity as usize {
            return Err(());
        }
        unsafe {
            ptr::copy_nonoverlapping(buffer.as_ptr(), out, bytes);
            written.write(bytes as u32);
        }
        Ok(())
    })
}

unsafe extern "C" fn restore(handle: u64, state: *const u8, length: u32) -> i32 {
    status(|| {
        let length = length as usize;
        if cfg!(feature = "restore-failure") || state.is_null() || length > MAX_STATE_BYTES {
            return Err(());
        }
        let mut instance = instance(handle)?;
        let buffer = unsafe { slice::from_raw_parts(state, length) };
        unsafe { instance.as_mut() }.restore(buffer).map_err(|_| ())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn zeph_gameplay_query(abi: u32, out: *mut ApiV1, capacity: u32) -> i32 {
    status(|| {
        let size = size_of::<ApiV1>() as u32;
        if abi != ABI_VERSION || capacity < size || out.is_null() || !out.is_aligned() {
            return Err(());
        }
        let version = ABI_VERSION + u32::from(cfg!(feature = "abi-mismatch"));
        unsafe {
            out.write(ApiV1 {
                version,
                size,
                capabilities: MOVE_CAPABILITY,
                create: Some(create),
                destroy: Some(destroy),
                step: Some(step),
                save: Some(save),
                restore: Some(restore),
            });
        }
        Ok(())
    })
}
