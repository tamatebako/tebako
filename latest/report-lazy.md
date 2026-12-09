# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.228 | 0.232 | 0.002 | 0.230 | 0.228 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.228 | 0.232 | 0.002 | 0.229 | 0.227 | 70.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.232 | 0.230 | 0.232 | 0.001 | 0.231 | 0.230 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.372 | 2.369 | 2.391 | 0.012 | 2.377 | 2.507 | 50.0 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.428 | 0.436 | 0.003 | 0.432 | 0.430 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.431 | 0.430 | 0.432 | 0.001 | 0.431 | 0.430 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.433 | 0.431 | 0.433 | 0.001 | 0.432 | 0.431 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.580 | 2.571 | 2.614 | 0.022 | 2.588 | 2.714 | 49.5 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.257 | 0.257 | 0.260 | 0.001 | 0.258 | 0.256 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.257 | 0.255 | 0.257 | 0.001 | 0.256 | 0.256 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.257 | 0.257 | 0.257 | 0.000 | 0.257 | 0.257 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.383 | 2.373 | 2.386 | 0.007 | 2.381 | 2.521 | 158.4 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.412 | 0.409 | 0.416 | 0.003 | 0.412 | 0.410 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.413 | 0.409 | 0.415 | 0.003 | 0.412 | 0.413 | 102.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.410 | 0.410 | 0.413 | 0.002 | 0.411 | 0.409 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.546 | 2.541 | 2.581 | 0.022 | 2.556 | 2.675 | 62.3 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.286 | 0.284 | 0.293 | 0.004 | 0.287 | 0.285 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.288 | 0.286 | 0.290 | 0.002 | 0.288 | 0.286 | 79.6 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.284 | 0.282 | 0.284 | 0.001 | 0.283 | 0.283 | 80.0 | 1.00× |
| lazy-ruby | 3 | 6.905 | 6.810 | 6.911 | 0.057 | 6.875 | 6.970 | 51.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.502 | 0.500 | 0.514 | 0.006 | 0.505 | 0.502 | 79.5 | 1.00× |
| lazy-ruby | 5 | 0.504 | 0.500 | 0.508 | 0.003 | 0.505 | 0.504 | 79.7 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.506 | 0.500 | 0.509 | 0.004 | 0.505 | 0.504 | 79.5 | 1.00× |
| lazy-ruby | 3 | 7.069 | 7.053 | 7.121 | 0.035 | 7.081 | 7.129 | 51.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.324 | 0.322 | 0.328 | 0.003 | 0.325 | 0.322 | 188.6 | 1.00× |
| lazy-ruby | 5 | 0.325 | 0.320 | 0.328 | 0.003 | 0.324 | 0.325 | 188.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.322 | 0.320 | 0.331 | 0.006 | 0.324 | 0.320 | 188.6 | 1.00× |
| lazy-ruby | 3 | 6.869 | 6.866 | 6.871 | 0.002 | 6.869 | 6.929 | 157.1 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.488 | 0.488 | 0.494 | 0.003 | 0.489 | 0.487 | 111.9 | 1.00× |
| lazy-ruby | 5 | 0.492 | 0.489 | 0.496 | 0.003 | 0.492 | 0.491 | 112.0 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.490 | 0.488 | 0.490 | 0.001 | 0.489 | 0.488 | 111.4 | 1.00× |
| lazy-ruby | 3 | 7.062 | 7.031 | 7.094 | 0.031 | 7.062 | 7.121 | 64.7 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.234 | 0.247 | 0.005 | 0.238 | 0.234 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.234 | 0.234 | 0.249 | 0.007 | 0.238 | 0.233 | 72.2 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.234 | 0.236 | 0.001 | 0.235 | 0.234 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.245 | 2.238 | 2.248 | 0.005 | 2.243 | 2.354 | 47.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.449 | 0.446 | 0.449 | 0.001 | 0.448 | 0.447 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.449 | 0.442 | 0.451 | 0.004 | 0.447 | 0.447 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.445 | 0.448 | 0.002 | 0.446 | 0.443 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.448 | 2.445 | 2.450 | 0.003 | 2.448 | 2.558 | 47.2 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.261 | 0.259 | 0.263 | 0.002 | 0.261 | 0.261 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.259 | 0.261 | 0.001 | 0.261 | 0.260 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.259 | 0.261 | 0.001 | 0.260 | 0.259 | 182.5 | 1.00× |
| lazy-ruby | 3 | 2.261 | 2.259 | 2.264 | 0.003 | 2.262 | 2.375 | 156.2 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.424 | 0.432 | 0.004 | 0.429 | 0.431 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.430 | 0.430 | 0.432 | 0.001 | 0.431 | 0.429 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.426 | 0.429 | 0.002 | 0.428 | 0.427 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.436 | 2.429 | 2.450 | 0.011 | 2.438 | 2.548 | 62.8 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.300 | 0.298 | 0.328 | 0.013 | 0.305 | 0.300 | 75.4 | 1.00× |
| lazy-ruby | 5 | 0.301 | 0.298 | 0.330 | 0.013 | 0.307 | 0.298 | 75.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.328 | 0.328 | 0.330 | 0.001 | 0.328 | 0.327 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.578 | 7.491 | 7.775 | 0.145 | 7.615 | 7.558 | 49.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.438 | 0.436 | 0.446 | 0.004 | 0.440 | 0.437 | 75.0 | 1.00× |
| lazy-ruby | 5 | 0.438 | 0.436 | 0.441 | 0.002 | 0.439 | 0.437 | 75.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.438 | 0.438 | 0.440 | 0.001 | 0.439 | 0.437 | 75.4 | 1.00× |
| lazy-ruby | 3 | 7.695 | 7.557 | 7.895 | 0.170 | 7.716 | 7.678 | 49.8 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.330 | 0.329 | 0.335 | 0.002 | 0.331 | 0.329 | 185.5 | 1.00× |
| lazy-ruby | 5 | 0.330 | 0.327 | 0.332 | 0.002 | 0.329 | 0.328 | 185.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.364 | 0.336 | 0.376 | 0.020 | 0.359 | 0.363 | 185.8 | 1.00× |
| lazy-ruby | 3 | 7.621 | 7.607 | 7.796 | 0.105 | 7.675 | 7.606 | 155.8 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.617 | 0.612 | 0.629 | 0.007 | 0.619 | 0.617 | 105.3 | 1.00× |
| lazy-ruby | 5 | 0.615 | 0.612 | 0.618 | 0.002 | 0.615 | 0.614 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.618 | 0.614 | 0.619 | 0.003 | 0.617 | 0.617 | 105.5 | 1.00× |
| lazy-ruby | 3 | 8.715 | 8.714 | 8.740 | 0.015 | 8.723 | 8.699 | 63.2 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.235 | 0.201 | 0.303 | 0.037 | 0.243 | 0.212 | 62.6 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.221 | 0.315 | 0.041 | 0.253 | 0.214 | 62.0 | 1.03× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.229 | 0.223 | 0.245 | 0.011 | 0.232 | 0.220 | 62.5 | 1.00× |
| lazy-ruby | 3 | 1.010 | 1.009 | 1.053 | 0.025 | 1.024 | 1.102 | 52.0 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.509 | 0.469 | 0.556 | 0.035 | 0.505 | 0.495 | 61.4 | 1.00× |
| lazy-ruby | 5 | 0.504 | 0.440 | 0.553 | 0.050 | 0.498 | 0.489 | 63.0 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.528 | 0.525 | 0.554 | 0.016 | 0.536 | 0.516 | 63.3 | 1.00× |
| lazy-ruby | 3 | 1.186 | 1.085 | 1.275 | 0.095 | 1.182 | 1.268 | 56.1 | 0.45× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.249 | 0.220 | 0.266 | 0.017 | 0.245 | 0.228 | 163.4 | 1.00× |
| lazy-ruby | 5 | 0.246 | 0.238 | 0.267 | 0.011 | 0.248 | 0.228 | 163.0 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.239 | 0.238 | 0.247 | 0.005 | 0.241 | 0.226 | 163.6 | 1.00× |
| lazy-ruby | 3 | 0.967 | 0.948 | 0.974 | 0.013 | 0.963 | 1.011 | 145.0 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.409 | 0.401 | 0.422 | 0.008 | 0.409 | 0.388 | 96.6 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.387 | 0.448 | 0.023 | 0.419 | 0.397 | 93.2 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.396 | 0.389 | 0.405 | 0.008 | 0.397 | 0.374 | 90.5 | 1.00× |
| lazy-ruby | 3 | 1.089 | 1.069 | 1.213 | 0.078 | 1.124 | 1.136 | 66.8 | 0.36× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.517 | 0.487 | 0.565 | 0.031 | 0.523 | 0.504 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.503 | 0.470 | 0.531 | 0.026 | 0.505 | 0.495 | 57.1 | 1.03× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.490 | 0.485 | 0.490 | 0.003 | 0.489 | 0.482 | 57.2 | 1.00× |
| lazy-ruby | 3 | 4.197 | 4.129 | 4.404 | 0.143 | 4.243 | 4.341 | 42.7 | 0.12× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.931 | 0.880 | 0.979 | 0.043 | 0.934 | 0.923 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.908 | 0.878 | 0.979 | 0.048 | 0.922 | 0.898 | 57.3 | 1.03× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.902 | 0.850 | 0.923 | 0.038 | 0.892 | 0.889 | 57.3 | 1.00× |
| lazy-ruby | 3 | 4.693 | 4.459 | 5.208 | 0.383 | 4.787 | 4.827 | 42.7 | 0.19× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.561 | 0.496 | 0.642 | 0.052 | 0.564 | 0.549 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.575 | 0.504 | 0.623 | 0.046 | 0.566 | 0.560 | 141.7 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.543 | 0.539 | 0.550 | 0.006 | 0.544 | 0.533 | 141.7 | 1.00× |
| lazy-ruby | 3 | 4.345 | 3.920 | 4.471 | 0.289 | 4.245 | 4.518 | 126.9 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.801 | 0.788 | 0.822 | 0.015 | 0.806 | 0.790 | 82.7 | 1.00× |
| lazy-ruby | 5 | 0.815 | 0.785 | 0.825 | 0.019 | 0.806 | 0.800 | 82.9 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.793 | 0.779 | 0.956 | 0.098 | 0.843 | 0.779 | 82.8 | 1.00× |
| lazy-ruby | 3 | 5.109 | 4.445 | 5.570 | 0.566 | 5.041 | 5.275 | 46.6 | 0.16× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.97

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.251 | 0.246 | 0.256 | 0.003 | 0.251 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.249 | 0.248 | 0.254 | 0.002 | 0.250 | 0.250 | 68.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.254 | 0.250 | 0.260 | 0.005 | 0.255 | 0.250 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.853 | 0.851 | 0.869 | 0.010 | 0.858 | 0.891 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.452 | 0.460 | 0.004 | 0.456 | 0.453 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.452 | 0.447 | 0.469 | 0.011 | 0.457 | 0.438 | 68.0 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.464 | 0.451 | 0.471 | 0.010 | 0.462 | 0.438 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.056 | 1.049 | 1.069 | 0.010 | 1.058 | 1.109 | 58.8 | 0.44× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.308 | 0.303 | 0.315 | 0.004 | 0.308 | 0.312 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.309 | 0.304 | 0.311 | 0.003 | 0.308 | 0.312 | 109.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.312 | 0.304 | 0.317 | 0.007 | 0.311 | 0.297 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.905 | 0.901 | 0.910 | 0.005 | 0.905 | 0.938 | 100.1 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.524 | 0.519 | 0.531 | 0.005 | 0.524 | 0.531 | 109.0 | 1.00× |
| lazy-ruby | 5 | 0.522 | 0.517 | 0.547 | 0.012 | 0.527 | 0.531 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.530 | 0.517 | 0.531 | 0.008 | 0.526 | 0.531 | 109.2 | 1.00× |
| lazy-ruby | 3 | 1.117 | 1.111 | 1.130 | 0.009 | 1.119 | 1.156 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
