# tebako benchmark report — metanorma-v1-vs-v2

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.457 | 0.453 | 0.474 | 0.008 | 0.460 | 0.248 | 176.3 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 98.809 | 98.422 | 99.616 | 0.439 | 98.902 | 115.897 | 1169.3 | 1.00× |
| v2-fat | 5 | 83.304 | 83.119 | 83.657 | 0.212 | 83.343 | 94.885 | 1714.4 | 1.19× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 106.531 | 106.194 | 106.869 | 0.477 | 106.531 | 124.082 | 1252.1 | 1.00× |
| v2-fat | 2 | 98.899 | 98.710 | 99.089 | 0.268 | 98.899 | 111.579 | 1807.2 | 1.08× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 48.647 | 48.189 | 48.821 | 0.287 | 48.547 | 59.036 | 853.7 | 1.00× |
| v2-fat | 5 | 28.536 | 28.432 | 28.778 | 0.131 | 28.581 | 42.370 | 1214.5 | 1.70× |
| v2-shim | 5 | 29.152 | 28.795 | 29.282 | 0.183 | 29.097 | 42.930 | 1219.9 | 1.67× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 52.605 | 52.025 | 53.185 | 0.820 | 52.605 | 63.432 | 852.1 | 1.00× |
| v2-fat | 2 | 36.517 | 35.870 | 37.165 | 0.916 | 36.517 | 50.461 | 1169.9 | 1.44× |
| v2-shim | 2 | 38.572 | 38.137 | 39.008 | 0.616 | 38.572 | 52.065 | 1182.8 | 1.36× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.902 | 0.857 | 0.944 | 0.035 | 0.905 | 0.253 | 179.2 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 68.339 | 66.843 | 69.053 | 0.830 | 68.223 | 83.518 | 1205.6 | 1.00× |
| v2-fat | 5 | 60.425 | 58.679 | 60.955 | 0.923 | 60.081 | 73.560 | 1685.3 | 1.13× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 74.316 | 73.982 | 74.650 | 0.472 | 74.316 | 89.164 | 1336.1 | 1.00× |
| v2-fat | 2 | 74.987 | 74.894 | 75.080 | 0.131 | 74.987 | 83.356 | 1768.4 | 0.99× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 34.643 | 33.898 | 35.436 | 0.576 | 34.579 | 45.111 | 908.5 | 1.00× |
| v2-fat | 5 | 22.759 | 22.603 | 23.070 | 0.178 | 22.775 | 37.473 | 1204.9 | 1.52× |
| v2-shim | 5 | 22.913 | 22.807 | 23.137 | 0.146 | 22.972 | 37.459 | 1215.2 | 1.51× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 39.407 | 39.145 | 39.670 | 0.371 | 39.407 | 49.004 | 902.3 | 1.00× |
| v2-fat | 2 | 33.832 | 32.715 | 34.949 | 1.580 | 33.832 | 46.019 | 1173.7 | 1.16× |
| v2-shim | 2 | 35.148 | 34.849 | 35.447 | 0.423 | 35.148 | 47.571 | 1170.9 | 1.12× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.240 | 0.238 | 0.244 | 0.003 | 0.240 | 0.239 | 177.8 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.453 | 6.448 | 6.479 | 0.013 | 6.458 | 1.708 | 127.8 | — |

Unavailable arms:

- compile-small-iso / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for linux-musl-arm64 — packed-mn shipped no asset for this triplet
- compile-medium-rice / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for linux-musl-arm64 — packed-mn shipped no asset for this triplet
- author-repress / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm
- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-small-iso / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-small-iso / v2-fat [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-medium-rice / v2-fat [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.389 | 0.383 | 0.391 | 0.003 | 0.388 | 0.388 | 176.0 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.251 | 6.242 | 6.290 | 0.019 | 6.259 | 1.847 | 129.5 | — |

Unavailable arms:

- author-repress / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm
- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-small-iso / v1-packed-mn [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-small-iso / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-small-iso / v2-fat [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-medium-rice / v1-packed-mn [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- compile-medium-rice / v2-fat [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261123.0558.1
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 1.049 | 1.015 | 1.087 | 0.027 | 1.047 | 0.610 | 181.3 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 176.961 | 174.400 | 198.126 | 9.766 | 180.818 | 184.421 | 2002.8 | 1.00× |
| v2-fat | 5 | 100.407 | 87.111 | 105.772 | 6.922 | 98.529 | 109.961 | 1887.8 | 1.76× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 186.269 | 185.755 | 186.782 | 0.726 | 186.269 | 191.977 | 2023.7 | 1.00× |
| v2-fat | 2 | 124.505 | 119.346 | 129.664 | 7.296 | 124.505 | 133.088 | 2054.9 | 1.50× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 113.261 | 101.104 | 115.104 | 5.814 | 111.292 | 118.081 | 1737.6 | 1.00× |
| v2-fat | 5 | 52.631 | 40.810 | 54.094 | 5.587 | 50.708 | 65.473 | 1242.0 | 2.15× |
| v2-shim | 5 | 44.294 | 42.341 | 50.051 | 3.123 | 44.921 | 56.154 | 1216.4 | 2.56× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 96.527 | 84.751 | 108.304 | 16.655 | 96.527 | 100.050 | 1730.6 | 1.00× |
| v2-fat | 2 | 60.690 | 59.252 | 62.128 | 2.034 | 60.690 | 72.558 | 1236.3 | 1.59× |
| v2-shim | 2 | 54.731 | 51.152 | 58.310 | 5.062 | 54.731 | 65.166 | 1228.1 | 1.76× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.87 · runtime 0.17.15-4.0.9 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 1.727 | 1.714 | 1.780 | 0.028 | 1.738 | 0.402 | 80.8 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 216.521 | 170.350 | 239.563 | 33.493 | 205.918 | 241.230 | 1262.3 | — |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 254.646 | 253.204 | 256.088 | 2.039 | 254.646 | 287.799 | 1370.7 | — |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 59.788 | 59.406 | 60.152 | 0.304 | 59.803 | 82.467 | 709.0 | — |
| v2-shim | 5 | 59.930 | 59.305 | 60.801 | 0.584 | 59.895 | 82.680 | 709.8 | — |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 105.018 | 99.724 | 110.313 | 7.488 | 105.018 | 136.265 | 737.6 | — |
| v2-shim | 2 | 99.073 | 77.473 | 120.674 | 30.548 | 99.073 | 127.549 | 729.1 | — |

Unavailable arms:

- compile-small-iso / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- compile-medium-rice / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261123.321.1
Versions: tebako 2.8.87 · runtime 0.17.16-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 135.383 | 133.814 | 136.535 | 1.034 | 135.183 | 166.203 | 1623.8 | 1.00× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 143.320 | 142.848 | 143.792 | 0.667 | 143.320 | 177.320 | 1505.0 | 1.00× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 67.987 | 67.770 | 69.773 | 0.833 | 68.292 | 93.328 | 1580.6 | 1.00× |
| v2-fat | 5 | 42.207 | 41.831 | 42.425 | 0.245 | 42.175 | 69.281 | 2582.9 | 1.61× |
| v2-shim | 5 | 43.994 | 43.456 | 44.713 | 0.469 | 44.005 | 72.531 | 2605.0 | 1.55× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 73.889 | 73.594 | 74.183 | 0.416 | 73.889 | 101.320 | 1586.0 | 1.00× |
| v2-shim | 2 | 50.486 | 49.227 | 51.746 | 1.781 | 50.486 | 80.789 | 2578.2 | 1.46× |

Failed runs:

- compile-small-iso / v2-fat [cold] #1 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-small-iso / v2-fat [cold] #2 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-medium-rice / v2-shim [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- compile-medium-rice / v2-fat [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)
- author-first-run / v2-tools [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.
