#![no_std]
#![no_main]

// Independent FlexSPI XIP full-proof validation for MCXA577.
// Goal:
//   Task 2: profile multiple functions internal vs external/XIP.
//   Task 3: validate cold/warm behavior, clock scaling, async executor load,
//           XIP rodata access, and result correctness.
//
// Output format intentionally matches Felipe's reference style for comparison:
//   S,<name>,<flexspi_mhz>,<internal>,<cold>,<warm>
//   A,<n_concurrent>,<flexspi_mhz>,<total>,<per_future>

use core::hint::black_box;

use defmt::{error, info, warn, unwrap};
use embassy_executor::Spawner;
use embassy_futures::join::join4;
use embassy_futures::yield_now;
use embassy_time::Timer;
use hal::clocks::periph_helpers::{Div4, FlexspiClockSel};
use hal::clocks::PoweredClock;
use hal::config::Config;
use hal::flexspi::{ClockConfig as FlexspiClockConfig, Flexspi, NorFlash};
use hal::pac::flexspi::Clrahbrxbuf;
use {defmt_rtt as _, embassy_mcxa as hal, panic_probe as _};

#[path = "../flexspi_common.rs"]
mod flexspi_common;
use flexspi_common::FLASH_CONFIG;

const FLEXSPI_AMBA_BASE: u32 = 0x8000_0000;
const FLASH_PAGE_SIZE: usize = 256;
const FLASH_SECTOR_SIZE: usize = 4096;

type KernelFn = extern "C" fn(u32) -> u32;

#[used]
#[unsafe(no_mangle)]
static TEST_SEED_DATA: [u32; 16] = [
    0x0000_0001, 0x0000_0002, 0x0000_0003, 0x0000_0004,
    0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444,
    0xAAAA_AAAA, 0x5555_5555, 0x1234_5678, 0x8765_4321,
    0xDEAD_BEEF, 0xCAFE_BABE, 0x0BAD_F00D, 0xFACE_CAFE,
];

#[unsafe(no_mangle)]
pub static mut FULLPROOF_RESULTS: [u32; 128] = [0; 128];

unsafe extern "C" {
    static __sxip: u8;
    static __exip: u8;
    static __sxip_load: u8;
}

fn save_result(index: usize, value: u32) {
    unsafe {
        let base = core::ptr::addr_of_mut!(FULLPROOF_RESULTS).cast::<u32>();
        core::ptr::write_volatile(base.add(index), value);
    }
}

fn dwt_init() {
    unsafe {
        let demcr = 0xE000_EDFC as *mut u32;
        let dwt_ctrl = 0xE000_1000 as *mut u32;
        let dwt_cyccnt = 0xE000_1004 as *mut u32;

        core::ptr::write_volatile(demcr, core::ptr::read_volatile(demcr) | (1 << 24));
        core::ptr::write_volatile(dwt_cyccnt, 0);
        core::ptr::write_volatile(dwt_ctrl, core::ptr::read_volatile(dwt_ctrl) | 1);
    }
}

fn cycles() -> u32 {
    unsafe { core::ptr::read_volatile(0xE000_1004 as *const u32) }
}

fn instruction_sync_barrier() {
    unsafe {
        core::arch::asm!("dsb sy");
        core::arch::asm!("isb sy");
    }
}

#[inline(never)]
fn invalidate_flexspi_read_cache() {
    let ahbcr = hal::pac::FLEXSPI0.ahbcr();
    ahbcr.modify(|w| w.set_clrahbrxbuf(Clrahbrxbuf::Val1));
    ahbcr.modify(|w| w.set_clrahbrxbuf(Clrahbrxbuf::Val0));
    instruction_sync_barrier();
}

#[cortex_m_rt::exception]
unsafe fn HardFault(ef: &cortex_m_rt::ExceptionFrame) -> ! {
    let cfsr = unsafe { core::ptr::read_volatile(0xE000_ED28 as *const u32) };
    let hfsr = unsafe { core::ptr::read_volatile(0xE000_ED2C as *const u32) };
    error!(
        "HardFault: pc=0x{=u32:08x} cfsr=0x{=u32:08x} hfsr=0x{=u32:08x}",
        ef.pc(),
        cfsr,
        hfsr
    );
    loop {}
}

// -------------------- Workload bodies --------------------

#[inline(always)]
fn add_body(x: u32) -> u32 {
    x.wrapping_add(0x9E37_79B1)
}

#[inline(always)]
fn fnv_body(x: u32) -> u32 {
    let mut hash = 0x811C_9DC5u32;
    let mut i = 0usize;

    while i < TEST_SEED_DATA.len() {
        let v = unsafe { core::ptr::read_volatile(TEST_SEED_DATA.as_ptr().add(i)) };
        hash ^= v ^ x.rotate_left(i as u32);
        hash = hash.wrapping_mul(0x0100_0193);
        i += 1;
    }

    hash
}

#[inline(always)]
fn checksum_body(x: u32) -> u32 {
    let mut sum = x;
    let mut mix = 0x1357_2468u32;
    let mut i = 0usize;

    while i < TEST_SEED_DATA.len() {
        let v = unsafe { core::ptr::read_volatile(TEST_SEED_DATA.as_ptr().add(i)) };
        sum = sum.wrapping_add(v);
        mix = mix.rotate_left(3) ^ v ^ x;
        sum = sum.wrapping_add(mix.rotate_right(5));
        mix = mix.wrapping_add(sum ^ 0xA5A5_5A5A);
        i += 1;
    }

    sum ^ mix
}

#[inline(always)]
fn matmul_body(x: u32) -> u32 {
    let mut a = [0u32; 16];
    let mut b = [0u32; 16];

    let mut k = x ^ 0xCAFE_BABE;
    let mut i = 0usize;

    while i < 16 {
        k = k.wrapping_mul(1664525).wrapping_add(1013904223);
        a[i] = k >> 7;
        k = k.wrapping_mul(1664525).wrapping_add(1013904223);
        b[i] = k >> 9;
        i += 1;
    }

    let mut acc = 0u32;
    let mut row = 0usize;

    while row < 4 {
        let mut col = 0usize;
        while col < 4 {
            let mut s = 0u32;
            let mut n = 0usize;
            while n < 4 {
                s = s.wrapping_add(a[row * 4 + n].wrapping_mul(b[n * 4 + col]));
                n += 1;
            }
            acc = acc.wrapping_add(s.rotate_left((row * 4 + col) as u32));
            col += 1;
        }
        row += 1;
    }

    acc
}

#[inline(always)]
fn popcount_body(x: u32) -> u32 {
    let mut count = 0u32;
    let mut j = 0usize;

    while j < TEST_SEED_DATA.len() {
        let mut v = unsafe { core::ptr::read_volatile(TEST_SEED_DATA.as_ptr().add(j)) } ^ x;
        let mut i = 0u32;
        while i < 32 {
            count = count.wrapping_add((v >> i) & 1);
            i += 1;
        }
        v = v.rotate_left(3);
        count ^= v & 0xF;
        j += 1;
    }

    count
}

const fn build_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0u32;

    while n < 256 {
        let mut c = n;
        let mut k = 0u32;

        while k < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            k += 1;
        }

        table[n as usize] = c;
        n += 1;
    }

    table
}

static CRC_TABLE_INTERNAL: [u32; 256] = build_crc_table();

#[used]
#[unsafe(link_section = ".xip_rodata")]
static CRC_TABLE_XIP: [u32; 256] = build_crc_table();

#[inline(always)]
fn crc_body(x: u32, table: &[u32; 256]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let mut i = 0usize;

    while i < TEST_SEED_DATA.len() {
        let word = unsafe { core::ptr::read_volatile(TEST_SEED_DATA.as_ptr().add(i)) } ^ x;

        let mut b = 0usize;
        while b < 4 {
            let byte = ((word >> (b * 8)) & 0xFF) as u32;
            let idx = ((crc ^ byte) & 0xFF) as usize;
            crc = (crc >> 8) ^ table[idx];
            b += 1;
        }

        i += 1;
    }

    !crc
}

// -------------------- Internal / XIP function pairs --------------------

macro_rules! pair {
    ($internal:ident, $xip:ident, $body:path) => {
        #[inline(never)]
        extern "C" fn $internal(seed: u32) -> u32 {
            $body(seed)
        }

        #[unsafe(link_section = ".xip_text")]
        #[inline(never)]
        extern "C" fn $xip(seed: u32) -> u32 {
            $body(seed)
        }
    };
}

pair!(add_internal, add_xip, add_body);
pair!(fnv_internal, fnv_xip, fnv_body);
pair!(checksum_internal, checksum_xip, checksum_body);
pair!(matmul_internal, matmul_xip, matmul_body);
pair!(popcount_internal, popcount_xip, popcount_body);

#[inline(never)]
extern "C" fn crc_internal(seed: u32) -> u32 {
    crc_body(seed, &CRC_TABLE_INTERNAL)
}

#[unsafe(link_section = ".xip_text")]
#[inline(never)]
extern "C" fn crc_xip(seed: u32) -> u32 {
    crc_body(seed, &CRC_TABLE_XIP)
}


#[unsafe(link_section = ".xip_text")]
#[inline(never)]
extern "C" fn async_step_xip(seed: u32) -> u32 {
    seed.rotate_left(5)
        .wrapping_add(0x6D2B_79F5)
        .wrapping_mul(0x045D_9F3B)
        ^ 0xA5A5_5A5A
}
#[inline(never)]
fn time_one_call(f: KernelFn, seed: u32) -> (u32, u32) {
    let start = cycles();
    let result = f(black_box(seed));
    let elapsed = cycles().wrapping_sub(start);
    (black_box(result), elapsed)
}

async fn xip_async_future(f: KernelFn, seed: u32, rounds: u32) -> u32 {
    let mut acc = seed;
    let mut i = 0u32;

    while i < rounds {
        acc = f(acc);
        yield_now().await;
        i += 1;
    }

    acc
}

fn verify_and_program_xip_image<M: hal::flexspi::Mode>(flash: &mut NorFlash<'_, M>) {
    let vma = core::ptr::addr_of!(__sxip) as usize;
    let end = core::ptr::addr_of!(__exip) as usize;
    let lma = core::ptr::addr_of!(__sxip_load) as usize;

    let len = end - vma;
    let flash_offset = (vma - FLEXSPI_AMBA_BASE as usize) as u32;

    info!(
        "XIP image vma=0x{:08x} lma=0x{:08x} len={} offset=0x{:08x}",
        vma as u32,
        lma as u32,
        len as u32,
        flash_offset
    );

    if len == 0 {
        error!("XIP image length is zero");
        loop {}
    }

    let image = unsafe { core::slice::from_raw_parts(lma as *const u8, len) };

    let sector_count = len.div_ceil(FLASH_SECTOR_SIZE);
    let mut sector = 0usize;

    while sector < sector_count {
        unwrap!(flash.blocking_erase_sector(
            flash_offset + (sector * FLASH_SECTOR_SIZE) as u32
        ));
        sector += 1;
    }

    let mut page_buf = [0xFFu8; FLASH_PAGE_SIZE];
    let mut off = 0usize;

    while off < len {
        page_buf.fill(0xFF);

        let chunk = core::cmp::min(FLASH_PAGE_SIZE, len - off);
        let prog_len = (chunk + 7) & !7;

        page_buf[..chunk].copy_from_slice(&image[off..off + chunk]);

        unwrap!(flash.blocking_page_program(
            flash_offset + off as u32,
            &page_buf[..prog_len]
        ));

        off += chunk;
    }

    let mut i = 0usize;
    while i < len {
        let want = image[i];
        let got = unsafe { core::ptr::read_volatile((vma + i) as *const u8) };

        if got != want {
            error!(
                "XIP verify mismatch at byte {} got=0x{:02x} want=0x{:02x}",
                i as u32,
                got,
                want
            );
            loop {}
        }

        i += 1;
    }

    info!("XIP image programmed and verified");
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut p = hal::init(Config::default());

    dwt_init();

    info!("# OUR_FULLPROOF");
    info!("# S,name,flexspi_mhz,internal,cold,warm");
    info!("# A,n,flexspi_mhz,total,per_future");

    let kernels: [(&str, KernelFn, KernelFn); 6] = [
        ("add", add_internal, add_xip),
        ("fnv_hash", fnv_internal, fnv_xip),
        ("checksum", checksum_internal, checksum_xip),
        ("matrix_mult", matmul_internal, matmul_xip),
        ("bit_count", popcount_internal, popcount_xip),
        ("crc32", crc_internal, crc_xip),
    ];

    // Product flash Quad Read max clock is 133 MHz.
    // FRO_HF = 192 MHz, so:
    //   div=1 => 192 MHz  OUT OF SPEC, stress only
    //   div=2 => 96 MHz   product-safe highest tested point
    //   div=3 => 64 MHz   product-safe
    //   div=4 => 48 MHz   product-safe
    //   div=5 => 38 MHz   product-safe
    //   div=6 => 32 MHz   product-safe
    //
    // Keep 192 MHz disabled by default. Enable only for stress characterization,
    // not for product recommendation or Task 3 product-safe validation.
    const MAX_PRODUCT_QUAD_READ_MHZ: u32 = 133;
    const ENABLE_OVERSPEC_192MHZ_STRESS: bool = false;

    let min_div = if ENABLE_OVERSPEC_192MHZ_STRESS { 1 } else { 2 };

    for div in (min_div..=6).rev() {
        let flexspi_clock = FlexspiClockConfig {
            power: PoweredClock::NormalEnabledDeepSleepDisabled,
            source: FlexspiClockSel::FroHf,
            div: unwrap!(Div4::from_divisor(div)),
        };

        let flexspi = unwrap!(Flexspi::new_blocking(
            p.FLEXSPI0.reborrow(),
            p.P3_0.reborrow(),
            p.P3_7.reborrow(),
            p.P3_6.reborrow(),
            p.P3_8.reborrow(),
            p.P3_9.reborrow(),
            p.P3_10.reborrow(),
            p.P3_11.reborrow(),
            flexspi_clock,
            FLASH_CONFIG,
        ));

        let mut flash = NorFlash::new(flexspi);

        verify_and_program_xip_image(&mut flash);

        instruction_sync_barrier();

        let seed = 0xC0FF_EE00u32;
        let freq_mhz = (192 / div) as u32;

        if freq_mhz > MAX_PRODUCT_QUAD_READ_MHZ {
            warn!(
                "# OVERSPEC_STRESS_ONLY flexspi_mhz={} max_product_quad_read_mhz={}",
                freq_mhz,
                MAX_PRODUCT_QUAD_READ_MHZ
            );
        } else {
            info!(
                "# PRODUCT_SAFE flexspi_mhz={} max_product_quad_read_mhz={}",
                freq_mhz,
                MAX_PRODUCT_QUAD_READ_MHZ
            );
        }

        let mut result_index = 0usize;

        for (name, internal_fn, xip_fn) in kernels {
            let (ri, internal_cycles) = time_one_call(internal_fn, seed);

            invalidate_flexspi_read_cache();
            let (rc, cold_cycles) = time_one_call(xip_fn, seed);

            let (rw, warm_cycles) = time_one_call(xip_fn, seed);

            if ri != rc || ri != rw {
                error!(
                    "{=str}: MISMATCH internal=0x{=u32:08x} cold=0x{=u32:08x} warm=0x{=u32:08x}",
                    name,
                    ri,
                    rc,
                    rw
                );
                loop {}
            }

            save_result(result_index, ri);
            save_result(result_index + 1, internal_cycles);
            save_result(result_index + 2, cold_cycles);
            save_result(result_index + 3, warm_cycles);
            result_index += 4;

            warn!(
                "S,{},{},{},{},{}",
                name,
                freq_mhz,
                internal_cycles,
                cold_cycles,
                warm_cycles
            );
        }

        const ASYNC_ROUNDS: u32 = 16;

        // Task 3 executor timing:
        // Keep this as a warm-XIP async workload so it measures executor
        // amortization, not cold FlexSPI refetch cost. Cold/warm XIP behavior
        // is already validated by the S rows.
        let prime = async_step_xip(seed);
        black_box(prime);
        instruction_sync_barrier();

        let start = cycles();
        let r1 = xip_async_future(async_step_xip, seed, ASYNC_ROUNDS).await;
        let single = cycles().wrapping_sub(start);
        black_box(r1);

        let start = cycles();
        let r4 = join4(
            xip_async_future(async_step_xip, seed ^ 0x11, ASYNC_ROUNDS),
            xip_async_future(async_step_xip, seed ^ 0x22, ASYNC_ROUNDS),
            xip_async_future(async_step_xip, seed ^ 0x33, ASYNC_ROUNDS),
            xip_async_future(async_step_xip, seed ^ 0x44, ASYNC_ROUNDS),
        )
        .await;
        let four = cycles().wrapping_sub(start);
        black_box(r4);

        warn!("A,1,{},{},{}", freq_mhz, single, single);
        warn!("A,4,{},{},{}", freq_mhz, four, four / 4);
    }

    info!("profiling complete");
    info!("OUR_FULLPROOF PASSED");

    loop {
        Timer::after_secs(1).await;
    }
}


