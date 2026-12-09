# tebako benchmark report — metanorma-v1-vs-v2

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.991 | 0.975 | 1.056 | 0.033 | 1.003 | 0.271 | 177.6 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 104.793 | 104.359 | 107.436 | 1.224 | 105.353 | 122.971 | 1167.2 | 1.00× |
| v2-fat | 5 | 88.481 | 87.832 | 90.756 | 1.186 | 88.725 | 103.359 | 1740.2 | 1.18× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 112.920 | 112.778 | 113.063 | 0.202 | 112.920 | 130.909 | 1251.7 | 1.00× |
| v2-fat | 2 | 105.502 | 105.444 | 105.559 | 0.081 | 105.502 | 117.703 | 1807.7 | 1.07× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 52.404 | 51.620 | 52.847 | 0.453 | 52.316 | 64.317 | 853.9 | 1.00× |
| v2-fat | 5 | 30.575 | 29.368 | 30.961 | 0.656 | 30.423 | 45.275 | 1216.3 | 1.71× |
| v2-shim | 5 | 31.102 | 30.226 | 31.418 | 0.476 | 31.013 | 46.251 | 1223.3 | 1.68× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 57.206 | 56.750 | 57.662 | 0.645 | 57.206 | 68.560 | 855.3 | 1.00× |
| v2-fat | 2 | 40.820 | 40.079 | 41.561 | 1.047 | 40.820 | 53.861 | 1175.4 | 1.40× |
| v2-shim | 2 | 43.478 | 42.928 | 44.028 | 0.778 | 43.478 | 55.521 | 1177.9 | 1.32× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.573 | 0.563 | 0.661 | 0.047 | 0.600 | 0.366 | 182.0 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 124.360 | 123.276 | 126.729 | 1.383 | 124.561 | 152.317 | 1196.1 | 1.00× |
| v2-fat | 5 | 105.729 | 104.004 | 107.456 | 1.594 | 105.627 | 120.874 | 1700.8 | 1.18× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 133.219 | 132.497 | 133.942 | 1.022 | 133.219 | 162.003 | 1308.0 | 1.00× |
| v2-fat | 2 | 127.832 | 127.506 | 128.158 | 0.461 | 127.832 | 146.587 | 1770.3 | 1.04× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 63.120 | 61.860 | 63.617 | 0.676 | 62.986 | 81.763 | 908.2 | 1.00× |
| v2-fat | 5 | 40.115 | 39.940 | 40.346 | 0.151 | 40.136 | 65.159 | 1211.1 | 1.57× |
| v2-shim | 5 | 41.085 | 40.907 | 41.675 | 0.300 | 41.175 | 66.830 | 1213.4 | 1.54× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 67.895 | 67.672 | 68.118 | 0.315 | 67.895 | 87.373 | 901.2 | 1.00× |
| v2-fat | 2 | 54.371 | 54.356 | 54.386 | 0.021 | 54.371 | 78.890 | 1178.8 | 1.25× |
| v2-shim | 2 | 59.540 | 58.854 | 60.225 | 0.970 | 59.540 | 86.311 | 1176.8 | 1.14× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.246 | 0.244 | 0.248 | 0.001 | 0.246 | 0.245 | 180.5 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.471 | 6.461 | 6.566 | 0.043 | 6.490 | 1.739 | 130.1 | — |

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
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.332 | 0.330 | 0.336 | 0.003 | 0.333 | 0.331 | 179.1 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.090 | 6.069 | 6.109 | 0.015 | 6.088 | 1.599 | 131.7 | — |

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

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 1.786 | 1.708 | 1.874 | 0.061 | 1.785 | 0.600 | 182.6 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 182.352 | 148.381 | 225.381 | 27.843 | 183.368 | 188.341 | 2012.8 | 1.00× |
| v2-fat | 5 | 96.565 | 86.870 | 106.758 | 7.359 | 95.916 | 104.771 | 1896.9 | 1.89× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 159.753 | 147.678 | 171.828 | 17.076 | 159.753 | 167.055 | 2005.5 | 1.00× |
| v2-fat | 2 | 104.621 | 103.837 | 105.405 | 1.109 | 104.621 | 112.444 | 2086.8 | 1.53× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 102.009 | 96.102 | 112.537 | 6.316 | 102.606 | 106.878 | 1716.5 | 1.00× |
| v2-fat | 5 | 49.058 | 42.349 | 58.697 | 6.035 | 49.614 | 62.009 | 1245.6 | 2.08× |
| v2-shim | 5 | 42.237 | 38.838 | 45.271 | 2.363 | 41.979 | 53.785 | 1215.0 | 2.42× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 136.258 | 121.417 | 151.098 | 20.988 | 136.258 | 141.012 | 1749.5 | 1.00× |
| v2-fat | 2 | 59.651 | 52.734 | 66.567 | 9.782 | 59.651 | 66.133 | 1258.2 | 2.28× |
| v2-shim | 2 | 57.715 | 56.900 | 58.529 | 1.152 | 57.715 | 68.339 | 1236.2 | 2.36× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.93 · runtime 0.17.15-4.0.9 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.889 | 0.874 | 0.901 | 0.010 | 0.888 | 0.340 | 81.1 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 236.314 | 229.796 | 251.591 | 9.369 | 239.773 | 268.426 | 1249.6 | — |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 231.431 | 223.845 | 239.017 | 10.728 | 231.431 | 256.380 | 1360.1 | — |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 96.209 | 84.523 | 137.284 | 21.203 | 102.366 | 133.465 | 714.7 | — |
| v2-shim | 5 | 98.244 | 87.393 | 117.921 | 11.808 | 99.825 | 132.881 | 713.5 | — |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 110.086 | 108.060 | 112.112 | 2.865 | 110.086 | 150.118 | 723.6 | — |
| v2-shim | 2 | 114.523 | 107.536 | 121.510 | 9.881 | 114.523 | 153.152 | 736.9 | — |

Unavailable arms:

- compile-small-iso / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- compile-medium-rice / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.93 · runtime 0.17.21-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 126.042 | 125.629 | 127.737 | 0.909 | 126.405 | 155.969 | 1518.5 | 1.00× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 137.350 | 135.671 | 139.029 | 2.375 | 137.350 | 168.359 | 1640.7 | 1.00× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 62.579 | 61.656 | 63.921 | 0.931 | 62.527 | 86.000 | 1588.2 | 1.00× |
| v2-fat | 5 | 38.807 | 38.642 | 39.493 | 0.382 | 39.003 | 65.000 | 2571.8 | 1.61× |
| v2-shim | 5 | 41.007 | 40.783 | 41.401 | 0.247 | 41.020 | 68.047 | 2614.2 | 1.53× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 68.622 | 66.943 | 70.302 | 2.375 | 68.622 | 94.727 | 1596.1 | 1.00× |
| v2-shim | 2 | 47.342 | 46.463 | 48.221 | 1.243 | 47.342 | 73.797 | 2572.4 | 1.45× |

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
