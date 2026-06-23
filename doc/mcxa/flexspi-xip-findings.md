# MCXA577 FlexSPI XIP Findings

## Purpose

This document captures only our independent FlexSPI XIP validation findings from `flexspi-xip-performance.rs`.

The goal was to validate external-flash Execute-in-Place (XIP) behavior for MCXA577 using our own test, with DWT cycle measurements for:

- Task 2: internal flash versus external XIP execution cost across multiple function types.
- Task 3: XIP timing behavior, cold/warm FlexSPI buffer behavior, product-safe clock scaling, async executor behavior, and practical placement guidance.

## Scope

Our test covered:

- Add
- FNV hash
- Checksum
- 4x4 matrix multiply
- Bit count
- CRC32
- Async workload with one future and four concurrent futures

The test also covered:

- Internal flash execution
- External XIP cold execution
- External XIP warm execution
- XIP rodata access through the CRC table
- Product-safe clock-setting sweep
- FlexSPI image program and verify before execution
- Async executor-load behavior

## Measurement Method

All performance numbers are DWT cycle counts.

The RTT log timestamp is not used for performance comparison. It is only a logging timestamp.

For each synchronous function, the test records:

| Field | Meaning |
|---|---|
| Internal | Function executed from internal flash |
| Cold XIP | First XIP execution after clearing the FlexSPI AHB read buffer |
| Warm XIP | Second XIP execution immediately after the cold call |
| Speedup | Improvement from the slowest product-safe setting to the highest product-safe setting |

For async, the test records:

| Field | Meaning |
|---|---|
| SingleFuture | One async future running alone |
| FourFuturePerFuture | Four concurrent futures, divided by four |
| Amortization | SingleFuture / FourFuturePerFuture |
| FourFutureTotalVsSingleX4 | Total four-future cost compared to running four single futures independently |

## Product-Safe Clock Policy

The over-spec fastest setting is not used for product-safe validation.

The latest test uses only product-safe FlexSPI settings. The over-spec stress point is intentionally excluded from the findings and recommendation.

The highest product-safe setting in this sweep is used as the recommended setting from this validation.

## Pass Criteria

The validation is considered passing only if all of the following are true:

- XIP image is programmed and verified.
- All internal and XIP function results match.
- No mismatch is reported.
- No HardFault or panic occurs.
- All product-safe sweep points complete.
- Async timing rows are printed.
- The test reaches `OUR_FULLPROOF PASSED`.

## Test Result

The latest run passed.

The test reported:

```text
XIP image programmed and verified
PRODUCT_SAFE sweep points completed
profiling complete
OUR_FULLPROOF PASSED
```

No mismatch, panic, or HardFault was reported.

## Task 2 Findings — Internal Flash vs External XIP

Task 2 is validated.

We successfully executed multiple function types from both internal flash and external XIP. The functions returned matching results, which confirms that external XIP execution is functionally correct.

Covered function types:

| Function | Purpose |
|---|---|
| add | Small hot code |
| fnv_hash | Low/mid compute |
| checksum | Medium compute |
| matrix_mult | Mid/high compute |
| bit_count | High loop-heavy compute |
| crc32 | XIP code plus XIP rodata access |
| async workload | Async executor path |

## Task 3 Findings — Timing Behavior

Task 3 is validated using DWT cycle counts.

### Finding 1: XIP cost improves as the clock setting increases

From the slowest product-safe setting to the highest product-safe setting, XIP cold execution improves by about 3x across the tested functions.

| Function | Internal Cycles at Highest Product-Safe Setting | Cold XIP Cycles at Slowest Product-Safe Setting | Cold XIP Cycles at Highest Product-Safe Setting | Improvement |
|---|---:|---:|---:|---:|
| add | 21 | 1497 | 513 | 2.92x |
| fnv_hash | 166 | 12966 | 4346 | 2.98x |
| checksum | 235 | 18688 | 6264 | 2.98x |
| matrix_mult | 345 | 40753 | 13655 | 2.98x |
| bit_count | 1338 | 175410 | 58764 | 2.98x |
| crc32 | 801 | 141248 | 48445 | 2.92x |

Conclusion:

XIP fetch cost scales strongly with the FlexSPI clock setting. The higher product-safe setting gives about 3x better XIP execution cost than the slowest product-safe setting.

### Finding 2: Small hot code benefits strongly from the FlexSPI buffer

The `add` function shows a strong cold-to-warm improvement.

| Function | Internal Cycles | Cold XIP Cycles at Slowest Product-Safe Setting | Warm XIP Cycles at Slowest Product-Safe Setting | Cold-to-Warm Benefit |
|---|---:|---:|---:|---:|
| add | 21 | 1497 | 23 | 65.09x |

At the highest product-safe setting:

| Function | Internal Cycles | Cold XIP Cycles | Warm XIP Cycles |
|---|---:|---:|---:|
| add | 21 | 513 | 23 |

Conclusion:

Small hot code can become almost internal-like after the FlexSPI buffer is warm. The first call is expensive, but repeated calls can be much cheaper if the code stays in the useful buffer window.

### Finding 3: Larger code does not get meaningful warm benefit

For larger functions, cold and warm XIP cycle counts are almost the same.

| Function | Cold XIP Cycles at Slowest Product-Safe Setting | Warm XIP Cycles at Slowest Product-Safe Setting | Cold XIP Cycles at Highest Product-Safe Setting | Warm XIP Cycles at Highest Product-Safe Setting |
|---|---:|---:|---:|---:|
| fnv_hash | 12966 | 12968 | 4346 | 4346 |
| checksum | 18688 | 18728 | 6264 | 6282 |
| matrix_mult | 40753 | 40796 | 13655 | 13672 |
| bit_count | 175410 | 175454 | 58764 | 58782 |
| crc32 | 141248 | 141296 | 48445 | 48462 |

Conclusion:

Large functions exceed the useful FlexSPI buffer residency. They keep paying external fetch cost on every call, so warm execution is not meaningfully faster than cold execution.

### Finding 4: Large XIP code remains much slower than internal flash

At the highest product-safe setting, larger XIP functions still have a significant penalty compared with internal flash.

| Function | Internal Cycles | Warm XIP Cycles | XIP Penalty |
|---|---:|---:|---:|
| fnv_hash | 166 | 4346 | 26.18x |
| checksum | 235 | 6282 | 26.73x |
| matrix_mult | 345 | 13672 | 39.63x |
| bit_count | 1338 | 58782 | 43.93x |
| crc32 | 801 | 48462 | 60.50x |

Conclusion:

External XIP is usable, but large or frequently called functions should not be moved to XIP if they are latency-sensitive.

### Finding 5: Async executor overhead is amortized under load

The async workload was measured with one future and four concurrent futures.

| Product-Safe Setting | Single Future Cycles | Four Futures Per-Future Cycles | Per-Future Improvement |
|---|---:|---:|---:|
| Setting 1 | 3324 | 2155 | 1.54x |
| Setting 2 | 3324 | 2155 | 1.54x |
| Setting 3 | 3324 | 2155 | 1.54x |
| Setting 4 | 3326 | 2158 | 1.54x |
| Setting 5 | 3324 | 2155 | 1.54x |

The total four-future cost is about 65% of running four single futures independently.

Conclusion:

Async has executor overhead, but the overhead is shared when multiple futures are ready. Four concurrent futures are not four times as expensive as one future. The per-future cost improves by about 1.54x.

## Practical Interpretation

External XIP works, but placement matters.

### Good candidates for XIP

Use XIP for:

- Large cold code
- Infrequently used code
- Initialization-only paths
- Feature code that is not latency-sensitive
- Code that helps reduce internal flash pressure

### Poor candidates for XIP

Avoid XIP for:

- Very hot loops
- Interrupt-sensitive paths
- Latency-critical code
- Frequently called large functions
- Performance-sensitive code that does not fit in the useful FlexSPI buffer window

### Small hot code

Small hot code may be acceptable from XIP if it stays warm in the FlexSPI buffer. The `add` test shows warm XIP can be close to internal flash for very small code.

However, internal flash is still the safest choice for critical hot paths.

### Large code

Large code should only be moved to XIP if it is cold or not latency-sensitive. The test shows large functions receive almost no warm benefit and remain significantly slower than internal flash.

## Recommendation

Use the highest product-safe setting validated in this sweep for XIP workloads.

Do not use the over-spec fastest setting as a product recommendation. Keep it only as an optional stress/debug datapoint if needed.

Recommended placement strategy:

| Code Type | Recommended Placement |
|---|---|
| Hot latency-sensitive code | Internal flash |
| Interrupt/timing critical code | Internal flash |
| Small repeated code with acceptable latency | Internal flash preferred, XIP possible if proven warm |
| Large cold code | External XIP |
| Rarely used feature code | External XIP |
| Initialization-only code | External XIP candidate |
| Code used for flash-size pressure relief | External XIP candidate after timing validation |

## Final Conclusion

Our validation confirms that FlexSPI XIP is functional and usable on MCXA577 when used carefully.

The main findings are:

- XIP execution works correctly.
- XIP cost improves about 3x from the slowest product-safe setting to the highest product-safe setting.
- Small hot code benefits strongly from the FlexSPI buffer.
- Larger code gets little or no warm benefit.
- Large XIP functions remain much slower than internal flash.
- Async executor overhead is amortized under concurrent load.
- XIP should be used mainly for large, cold, or infrequently executed code.
- Hot and latency-sensitive paths should stay internal.
