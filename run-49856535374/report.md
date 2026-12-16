# tebako benchmark report — metanorma-v1-vs-v2

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.739 | 0.706 | 0.789 | 0.030 | 0.741 | 0.292 | 181.8 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 100.026 | 98.957 | 104.948 | 2.402 | 100.767 | 117.552 | 1167.5 | 1.00× |
| v2-fat | 5 | 84.724 | 84.433 | 87.620 | 1.346 | 85.382 | 95.738 | 1729.7 | 1.18× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 110.412 | 110.129 | 110.695 | 0.400 | 110.412 | 128.420 | 1291.0 | 1.00× |
| v2-fat | 2 | 109.613 | 104.269 | 114.956 | 7.556 | 109.613 | 117.718 | 1821.2 | 1.01× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 49.925 | 49.453 | 50.674 | 0.520 | 50.054 | 60.668 | 853.4 | 1.00× |
| v2-fat | 5 | 29.463 | 29.287 | 30.100 | 0.399 | 29.667 | 43.579 | 1215.6 | 1.69× |
| v2-shim | 5 | 29.791 | 29.535 | 30.463 | 0.378 | 29.919 | 43.982 | 1228.6 | 1.68× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 54.410 | 53.407 | 55.414 | 1.419 | 54.410 | 65.307 | 851.5 | 1.00× |
| v2-fat | 2 | 39.196 | 38.282 | 40.109 | 1.292 | 39.196 | 51.340 | 1179.4 | 1.39× |
| v2-shim | 2 | 34.509 | 34.248 | 34.770 | 0.369 | 34.509 | 48.043 | 1221.0 | 1.58× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 1.292 | 1.276 | 1.302 | 0.010 | 1.291 | 0.408 | 218.0 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 110.937 | 109.745 | 113.982 | 1.601 | 111.337 | 134.722 | 1208.0 | 1.00× |
| v2-fat | 5 | 89.301 | 87.899 | 90.291 | 0.905 | 89.280 | 112.718 | 1726.0 | 1.24× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 123.060 | 119.324 | 126.795 | 5.283 | 123.060 | 145.955 | 1308.3 | 1.00× |
| v2-fat | 2 | 125.353 | 118.658 | 132.048 | 9.468 | 125.353 | 132.328 | 1787.8 | 0.98× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 56.379 | 56.117 | 57.322 | 0.492 | 56.473 | 73.101 | 908.6 | 1.00× |
| v2-fat | 5 | 34.340 | 33.835 | 34.490 | 0.250 | 34.264 | 56.455 | 1233.5 | 1.64× |
| v2-shim | 5 | 34.836 | 34.602 | 35.149 | 0.195 | 34.856 | 57.327 | 1236.8 | 1.62× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 62.077 | 62.052 | 62.102 | 0.036 | 62.077 | 79.786 | 901.3 | 1.00× |
| v2-fat | 2 | 52.772 | 51.470 | 54.073 | 1.841 | 52.772 | 72.804 | 1178.1 | 1.18× |
| v2-shim | 2 | 40.358 | 39.700 | 41.015 | 0.930 | 40.358 | 62.523 | 1234.7 | 1.54× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.246 | 0.246 | 0.250 | 0.002 | 0.247 | 0.245 | 181.7 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.470 | 6.464 | 6.474 | 0.004 | 6.470 | 1.739 | 131.2 | — |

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

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.324 | 0.316 | 0.326 | 0.004 | 0.323 | 0.322 | 179.4 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.369 | 6.366 | 6.410 | 0.021 | 6.383 | 1.786 | 132.8 | — |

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

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 1.446 | 1.321 | 1.733 | 0.175 | 1.488 | 0.883 | 189.1 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 156.707 | 131.332 | 175.843 | 16.269 | 154.405 | 160.585 | 2057.8 | 1.00× |
| v2-fat | 5 | 87.805 | 80.660 | 94.421 | 5.175 | 88.244 | 95.360 | 1900.2 | 1.78× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 148.958 | 144.757 | 153.160 | 5.941 | 148.958 | 153.620 | 2061.1 | 1.00× |
| v2-fat | 2 | 145.575 | 122.022 | 169.128 | 33.309 | 145.575 | 155.096 | 2004.4 | 1.02× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 105.160 | 99.069 | 122.977 | 9.300 | 107.292 | 110.440 | 1708.9 | 1.00× |
| v2-fat | 5 | 49.523 | 35.880 | 52.015 | 6.566 | 47.337 | 61.664 | 1250.6 | 2.12× |
| v2-shim | 5 | 42.246 | 37.567 | 48.036 | 3.830 | 42.944 | 54.763 | 1218.2 | 2.49× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 77.959 | 72.874 | 83.044 | 7.191 | 77.959 | 80.973 | 1636.2 | 1.00× |
| v2-fat | 2 | 51.799 | 44.789 | 58.808 | 9.913 | 51.799 | 61.237 | 1251.2 | 1.51× |
| v2-shim | 2 | 37.268 | 34.609 | 39.927 | 3.761 | 37.268 | 44.115 | 1231.1 | 2.09× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.104 · runtime 0.17.15-4.0.9 · payload 1.17.0-6 · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 202.623 | 183.744 | 212.497 | 11.206 | 201.778 | 228.989 | 1251.8 | — |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 229.716 | 211.847 | 247.586 | 25.271 | 229.716 | 255.249 | 1406.0 | — |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 78.475 | 64.865 | 95.389 | 12.150 | 78.986 | 110.945 | 716.1 | — |
| v2-shim | 5 | 77.270 | 71.854 | 118.712 | 19.601 | 85.662 | 105.348 | 713.5 | — |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 97.157 | 93.769 | 100.545 | 4.791 | 97.157 | 128.735 | 729.4 | — |
| v2-shim | 2 | 86.184 | 79.410 | 92.958 | 9.581 | 86.184 | 114.964 | 710.7 | — |

Unavailable arms:

- compile-small-iso / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- compile-medium-rice / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)
- author-first-run / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.104 · runtime 0.17.24-4.0.9 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 102.245 | 100.420 | 102.945 | 1.010 | 102.115 | 124.844 | 1557.4 | 1.00× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 169.634 | 109.976 | 229.292 | 84.369 | 169.634 | 132.609 | 1665.1 | 1.00× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 51.162 | 49.906 | 51.344 | 0.652 | 50.825 | 67.125 | 1605.6 | 1.00× |
| v2-fat | 5 | 31.820 | 31.071 | 32.628 | 0.591 | 31.866 | 51.688 | 2580.9 | 1.61× |
| v2-shim | 5 | 32.829 | 31.937 | 33.819 | 0.721 | 32.872 | 53.406 | 2564.1 | 1.56× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 89.034 | 58.926 | 119.142 | 42.579 | 89.034 | 71.758 | 1573.3 | 1.00× |
| v2-shim | 2 | 38.277 | 36.626 | 39.928 | 2.335 | 38.277 | 57.484 | 2551.1 | 2.33× |

Failed runs:

- compile-small-iso / v2-fat [cold] #1 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-small-iso / v2-fat [cold] #2 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-medium-rice / v2-shim [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- compile-medium-rice / v2-fat [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)
- author-first-run / v2-tools [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.
