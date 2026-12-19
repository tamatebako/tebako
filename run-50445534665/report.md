# tebako benchmark report — metanorma-v1-vs-v2

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.448 | 0.437 | 0.494 | 0.022 | 0.455 | 0.288 | 178.6 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 105.619 | 104.385 | 106.157 | 0.693 | 105.510 | 123.674 | 1171.5 | 1.00× |
| v2-fat | 5 | 88.431 | 87.292 | 89.154 | 0.762 | 88.275 | 105.421 | 1734.4 | 1.19× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 114.505 | 113.891 | 115.119 | 0.868 | 114.505 | 132.969 | 1252.3 | 1.00× |
| v2-fat | 2 | 107.734 | 107.536 | 107.933 | 0.280 | 107.734 | 121.679 | 1807.9 | 1.06× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 51.259 | 50.955 | 52.190 | 0.600 | 51.488 | 62.522 | 853.5 | 1.00× |
| v2-fat | 5 | 30.317 | 30.066 | 30.638 | 0.208 | 30.351 | 45.141 | 1218.0 | 1.69× |
| v2-shim | 5 | 30.991 | 30.653 | 31.542 | 0.348 | 31.102 | 46.173 | 1226.8 | 1.65× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 56.005 | 55.013 | 56.997 | 1.403 | 56.005 | 67.364 | 852.0 | 1.00× |
| v2-fat | 2 | 40.600 | 40.552 | 40.649 | 0.069 | 40.600 | 55.036 | 1181.2 | 1.38× |
| v2-shim | 2 | 35.752 | 35.590 | 35.914 | 0.229 | 35.752 | 50.177 | 1227.3 | 1.57× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.314 | 0.312 | 0.325 | 0.005 | 0.317 | 0.291 | 215.6 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 78.339 | 77.802 | 79.191 | 0.553 | 78.493 | 96.586 | 1208.5 | 1.00× |
| v2-fat | 5 | 62.834 | 62.764 | 63.047 | 0.113 | 62.855 | 73.597 | 1701.0 | 1.25× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 85.552 | 85.412 | 85.693 | 0.198 | 85.552 | 104.596 | 1351.2 | 1.00× |
| v2-fat | 2 | 82.616 | 82.188 | 83.044 | 0.605 | 82.616 | 97.153 | 1783.6 | 1.04× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 41.553 | 41.092 | 42.276 | 0.445 | 41.651 | 53.453 | 909.2 | 1.00× |
| v2-fat | 5 | 25.252 | 24.498 | 25.586 | 0.466 | 25.165 | 41.917 | 1237.0 | 1.65× |
| v2-shim | 5 | 25.699 | 25.148 | 25.741 | 0.268 | 25.528 | 42.173 | 1236.5 | 1.62× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 45.435 | 45.269 | 45.601 | 0.235 | 45.435 | 58.166 | 901.2 | 1.00× |
| v2-fat | 2 | 37.799 | 37.757 | 37.841 | 0.060 | 37.799 | 54.660 | 1183.8 | 1.20× |
| v2-shim | 2 | 28.756 | 28.085 | 29.427 | 0.949 | 28.756 | 42.447 | 1231.2 | 1.58× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.249 | 0.248 | 0.253 | 0.002 | 0.250 | 0.248 | 176.4 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 6.473 | 6.467 | 6.517 | 0.021 | 6.480 | 1.747 | 127.8 | — |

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

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.290 | 0.290 | 0.295 | 0.002 | 0.291 | 0.290 | 177.9 | — |

### author-repress — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 5.956 | 5.943 | 5.960 | 0.008 | 5.952 | 1.392 | 131.3 | — |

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

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### author-first-run — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-tools | 5 | 0.643 | 0.637 | 0.745 | 0.055 | 0.681 | 0.405 | 180.2 | — |

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 125.826 | 124.130 | 128.824 | 2.103 | 126.597 | 131.110 | 2013.5 | 1.00× |
| v2-fat | 5 | 75.286 | 73.798 | 77.637 | 1.451 | 75.464 | 82.250 | 1885.2 | 1.67× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 131.859 | 130.009 | 133.710 | 2.617 | 131.859 | 136.655 | 2031.9 | 1.00× |
| v2-fat | 2 | 90.831 | 88.465 | 93.196 | 3.345 | 90.831 | 96.703 | 1972.9 | 1.45× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 77.333 | 73.205 | 77.903 | 2.012 | 76.394 | 80.473 | 1736.3 | 1.00× |
| v2-fat | 5 | 38.324 | 37.944 | 39.950 | 0.838 | 38.690 | 46.563 | 1245.2 | 2.02× |
| v2-shim | 5 | 32.208 | 31.760 | 33.581 | 0.814 | 32.539 | 40.013 | 1215.4 | 2.40× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 79.248 | 78.866 | 79.630 | 0.540 | 79.248 | 82.336 | 1695.5 | 1.00× |
| v2-fat | 2 | 44.255 | 44.069 | 44.441 | 0.263 | 44.255 | 49.965 | 1241.5 | 1.79× |
| v2-shim | 2 | 39.266 | 37.170 | 41.361 | 2.963 | 39.266 | 46.312 | 1234.5 | 2.02× |

Unavailable arms:

- author-first-run / v2-tools [cold]: unavailable — v2-tools arms have no cold story — a cold press would re-resolve the runtime (a download) inside the measured span and the matrix is offline; the author-loop cells are warm

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.105 · runtime 0.17.15-4.0.9 · payload 1.17.0-6 · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 228.198 | 199.354 | 257.875 | 21.586 | 226.401 | 256.176 | 1244.6 | — |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 283.167 | 281.966 | 284.368 | 1.698 | 283.167 | 320.708 | 1349.5 | — |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 5 | 84.981 | 79.076 | 90.528 | 4.159 | 85.289 | 116.907 | 716.1 | — |
| v2-shim | 5 | 86.513 | 71.112 | 88.316 | 7.153 | 83.835 | 119.043 | 717.5 | — |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v2-fat | 2 | 108.184 | 102.900 | 113.469 | 7.474 | 108.184 | 138.637 | 730.6 | — |
| v2-shim | 2 | 94.992 | 91.783 | 98.201 | 4.538 | 94.992 | 127.786 | 712.9 | — |

Unavailable arms:

- compile-small-iso / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet
- compile-medium-rice / v1-packed-mn: unavailable — platforms.yaml: v1_asset is null for macos-x86_64 — packed-mn shipped no asset for this triplet

Failed runs:

- compile-medium-rice / v2-shim [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)
- author-first-run / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.105 · runtime 0.17.25-4.0.10 · payload 1.17.0-6 · packed-mn v1.14.4 (metanorma-cli 1.14.4) · image limnifs

### compile-medium-rice — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 167.926 | 164.407 | 172.730 | 3.140 | 168.455 | 202.562 | 1567.3 | 1.00× |

### compile-medium-rice — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 176.333 | 170.991 | 181.674 | 7.554 | 176.333 | 214.312 | 1513.4 | 1.00× |

### compile-small-iso — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 5 | 80.529 | 76.317 | 81.371 | 2.104 | 79.491 | 107.922 | 1557.5 | 1.00× |
| v2-fat | 5 | 49.322 | 46.768 | 51.722 | 1.988 | 49.615 | 80.266 | 2587.9 | 1.63× |
| v2-shim | 5 | 51.308 | 47.619 | 52.662 | 1.886 | 50.752 | 81.859 | 2560.7 | 1.57× |

### compile-small-iso — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs v1 |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1-packed-mn | 2 | 87.899 | 87.114 | 88.685 | 1.111 | 87.899 | 120.258 | 1582.8 | 1.00× |
| v2-shim | 2 | 59.351 | 57.695 | 61.008 | 2.343 | 59.351 | 93.797 | 2556.7 | 1.48× |

Failed runs:

- compile-small-iso / v2-fat [cold] #1 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-small-iso / v2-fat [cold] #2 (exit -1073741515): failed — exit -1073741515 (expected 0)
- compile-medium-rice / v2-shim [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- compile-medium-rice / v2-fat [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)
- author-repress / v2-tools [warm] #0 (exit 255): failed — warmup: exit 255 (expected 0)
- author-first-run / v2-tools [warm] #0 (exit -1073741515): failed — warmup: exit -1073741515 (expected 0)

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.
