# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.234 | 0.236 | 0.001 | 0.235 | 0.234 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.235 | 0.236 | 0.001 | 0.236 | 0.235 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.236 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.373 | 2.372 | 2.378 | 0.003 | 2.374 | 2.508 | 48.5 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.436 | 0.434 | 0.449 | 0.006 | 0.439 | 0.436 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.436 | 0.434 | 0.436 | 0.001 | 0.435 | 0.435 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.436 | 0.434 | 0.436 | 0.001 | 0.436 | 0.435 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.567 | 2.565 | 2.575 | 0.006 | 2.569 | 2.701 | 49.5 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.263 | 0.001 | 0.263 | 0.262 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.262 | 0.261 | 0.263 | 0.001 | 0.262 | 0.261 | 180.4 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.261 | 0.264 | 0.001 | 0.262 | 0.261 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.403 | 2.402 | 2.403 | 0.001 | 2.403 | 2.538 | 158.0 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.422 | 0.420 | 0.424 | 0.002 | 0.422 | 0.421 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.422 | 0.420 | 0.424 | 0.002 | 0.422 | 0.421 | 102.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.419 | 0.422 | 0.001 | 0.420 | 0.419 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.549 | 2.549 | 2.556 | 0.004 | 2.551 | 2.685 | 62.2 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.173 | 0.170 | 0.181 | 0.004 | 0.174 | 0.171 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.172 | 0.169 | 0.182 | 0.005 | 0.173 | 0.170 | 79.6 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.172 | 0.172 | 0.177 | 0.003 | 0.174 | 0.171 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.424 | 4.404 | 4.425 | 0.012 | 4.418 | 4.449 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.326 | 0.324 | 0.329 | 0.002 | 0.326 | 0.325 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.328 | 0.325 | 0.330 | 0.002 | 0.328 | 0.327 | 79.8 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.329 | 0.326 | 0.330 | 0.002 | 0.329 | 0.328 | 79.8 | 1.00× |
| lazy-ruby | 3 | 4.572 | 4.562 | 4.577 | 0.008 | 4.570 | 4.595 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.207 | 0.205 | 0.209 | 0.002 | 0.207 | 0.207 | 188.7 | 1.00× |
| lazy-ruby | 5 | 0.208 | 0.205 | 0.209 | 0.002 | 0.207 | 0.207 | 189.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.207 | 0.204 | 0.207 | 0.002 | 0.206 | 0.205 | 188.5 | 1.00× |
| lazy-ruby | 3 | 4.440 | 4.438 | 4.449 | 0.006 | 4.442 | 4.465 | 157.7 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.300 | 0.300 | 0.308 | 0.004 | 0.303 | 0.300 | 112.2 | 1.00× |
| lazy-ruby | 5 | 0.300 | 0.299 | 0.304 | 0.002 | 0.301 | 0.300 | 112.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.301 | 0.300 | 0.307 | 0.004 | 0.303 | 0.300 | 112.2 | 1.00× |
| lazy-ruby | 3 | 4.527 | 4.502 | 4.539 | 0.019 | 4.523 | 4.561 | 65.0 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.170 | 0.170 | 0.170 | 0.000 | 0.170 | 0.169 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.170 | 0.170 | 0.170 | 0.000 | 0.170 | 0.169 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.170 | 0.170 | 0.170 | 0.000 | 0.170 | 0.169 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.002 | 1.998 | 2.003 | 0.003 | 2.001 | 2.062 | 47.1 | 0.08× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.348 | 0.350 | 0.001 | 0.349 | 0.348 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.350 | 0.348 | 0.362 | 0.006 | 0.352 | 0.349 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.348 | 0.348 | 0.348 | 0.000 | 0.348 | 0.347 | 72.5 | 1.00× |
| lazy-ruby | 3 | 2.178 | 2.102 | 2.180 | 0.045 | 2.153 | 2.238 | 47.2 | 0.16× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.187 | 0.186 | 0.187 | 0.000 | 0.187 | 0.186 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.188 | 0.186 | 0.189 | 0.001 | 0.188 | 0.187 | 182.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.187 | 0.187 | 0.189 | 0.001 | 0.187 | 0.186 | 182.3 | 1.00× |
| lazy-ruby | 3 | 1.961 | 1.955 | 2.038 | 0.046 | 1.984 | 2.076 | 156.3 | 0.10× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.311 | 0.311 | 0.313 | 0.001 | 0.311 | 0.309 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.311 | 0.308 | 0.311 | 0.001 | 0.310 | 0.310 | 101.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.311 | 0.311 | 0.313 | 0.001 | 0.311 | 0.309 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.104 | 2.050 | 2.112 | 0.034 | 2.089 | 2.166 | 62.3 | 0.15× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.5 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.307 | 0.306 | 0.308 | 0.001 | 0.307 | 0.305 | 75.4 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.304 | 0.307 | 0.001 | 0.306 | 0.305 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.307 | 0.306 | 0.307 | 0.001 | 0.307 | 0.306 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.808 | 7.788 | 7.814 | 0.014 | 7.803 | 7.793 | 49.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.452 | 0.451 | 0.454 | 0.001 | 0.453 | 0.451 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.451 | 0.457 | 0.003 | 0.453 | 0.452 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.452 | 0.451 | 0.454 | 0.001 | 0.452 | 0.449 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.943 | 7.942 | 7.968 | 0.015 | 7.951 | 7.929 | 49.5 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.334 | 0.331 | 0.336 | 0.002 | 0.334 | 0.333 | 185.4 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.330 | 0.337 | 0.002 | 0.334 | 0.334 | 186.0 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.334 | 0.332 | 0.335 | 0.002 | 0.334 | 0.334 | 185.7 | 1.00× |
| lazy-ruby | 3 | 7.814 | 7.807 | 7.832 | 0.013 | 7.817 | 7.800 | 155.7 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.560 | 0.559 | 0.563 | 0.002 | 0.560 | 0.558 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.559 | 0.556 | 0.563 | 0.003 | 0.559 | 0.557 | 105.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.557 | 0.556 | 0.559 | 0.001 | 0.557 | 0.556 | 105.4 | 1.00× |
| lazy-ruby | 3 | 8.052 | 8.038 | 8.068 | 0.015 | 8.053 | 8.040 | 63.2 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.287 | 0.263 | 0.377 | 0.044 | 0.301 | 0.265 | 62.3 | 1.00× |
| lazy-ruby | 5 | 0.329 | 0.287 | 0.361 | 0.027 | 0.325 | 0.312 | 62.2 | 0.87× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.358 | 0.343 | 0.364 | 0.011 | 0.355 | 0.312 | 63.3 | 1.00× |
| lazy-ruby | 3 | 1.172 | 1.051 | 1.235 | 0.094 | 1.152 | 1.211 | 49.1 | 0.31× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.545 | 0.520 | 0.612 | 0.035 | 0.555 | 0.528 | 61.4 | 1.00× |
| lazy-ruby | 5 | 0.554 | 0.526 | 0.647 | 0.047 | 0.568 | 0.543 | 62.9 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.529 | 0.477 | 0.559 | 0.042 | 0.522 | 0.517 | 61.3 | 1.00× |
| lazy-ruby | 3 | 1.384 | 1.225 | 1.421 | 0.104 | 1.343 | 1.451 | 49.2 | 0.38× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.329 | 0.321 | 0.360 | 0.016 | 0.333 | 0.306 | 163.5 | 1.00× |
| lazy-ruby | 5 | 0.337 | 0.303 | 0.356 | 0.022 | 0.331 | 0.309 | 162.9 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.314 | 0.288 | 0.342 | 0.027 | 0.315 | 0.295 | 164.0 | 1.00× |
| lazy-ruby | 3 | 1.260 | 1.115 | 1.281 | 0.090 | 1.219 | 1.360 | 151.8 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.506 | 0.448 | 0.526 | 0.030 | 0.500 | 0.489 | 90.9 | 1.00× |
| lazy-ruby | 5 | 0.498 | 0.440 | 0.558 | 0.047 | 0.500 | 0.480 | 94.4 | 1.02× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.586 | 0.560 | 0.653 | 0.048 | 0.600 | 0.577 | 90.9 | 1.00× |
| lazy-ruby | 3 | 1.514 | 1.511 | 1.537 | 0.014 | 1.521 | 1.615 | 66.4 | 0.39× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.489 | 0.403 | 0.587 | 0.069 | 0.488 | 0.473 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.499 | 0.411 | 0.532 | 0.047 | 0.479 | 0.486 | 57.1 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.455 | 0.421 | 0.460 | 0.021 | 0.445 | 0.443 | 57.1 | 1.00× |
| lazy-ruby | 3 | 4.231 | 3.886 | 4.414 | 0.268 | 4.177 | 4.355 | 42.6 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.922 | 0.822 | 1.208 | 0.154 | 0.959 | 0.915 | 57.5 | 1.00× |
| lazy-ruby | 5 | 0.887 | 0.871 | 0.945 | 0.037 | 0.904 | 0.878 | 57.1 | 1.04× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.854 | 0.836 | 0.877 | 0.020 | 0.856 | 0.841 | 57.1 | 1.00× |
| lazy-ruby | 3 | 4.697 | 4.425 | 4.830 | 0.206 | 4.651 | 4.781 | 42.8 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.555 | 0.501 | 0.593 | 0.039 | 0.544 | 0.537 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.509 | 0.504 | 0.578 | 0.031 | 0.524 | 0.497 | 141.9 | 1.09× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.526 | 0.509 | 0.527 | 0.010 | 0.520 | 0.513 | 141.7 | 1.00× |
| lazy-ruby | 3 | 4.159 | 4.146 | 4.232 | 0.046 | 4.179 | 4.305 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.840 | 0.797 | 0.999 | 0.097 | 0.892 | 0.829 | 82.9 | 1.00× |
| lazy-ruby | 5 | 0.883 | 0.799 | 0.899 | 0.042 | 0.867 | 0.873 | 83.3 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.928 | 0.755 | 0.945 | 0.105 | 0.876 | 0.911 | 83.2 | 1.00× |
| lazy-ruby | 3 | 4.315 | 4.068 | 4.379 | 0.164 | 4.254 | 4.423 | 46.8 | 0.21× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.95

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.191 | 0.188 | 0.193 | 0.002 | 0.191 | 0.188 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.192 | 0.188 | 0.195 | 0.003 | 0.192 | 0.188 | 68.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.194 | 0.192 | 0.196 | 0.002 | 0.194 | 0.188 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.664 | 0.657 | 0.673 | 0.008 | 0.665 | 0.688 | 58.7 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.343 | 0.359 | 0.006 | 0.350 | 0.344 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.345 | 0.342 | 0.353 | 0.005 | 0.346 | 0.344 | 68.3 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.349 | 0.346 | 0.352 | 0.003 | 0.349 | 0.359 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.819 | 0.811 | 0.827 | 0.008 | 0.819 | 0.828 | 58.8 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.235 | 0.246 | 0.005 | 0.238 | 0.234 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.235 | 0.234 | 0.237 | 0.001 | 0.235 | 0.234 | 109.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.243 | 0.236 | 0.243 | 0.004 | 0.241 | 0.234 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.710 | 0.701 | 0.712 | 0.006 | 0.708 | 0.734 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.406 | 0.404 | 0.433 | 0.012 | 0.411 | 0.422 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.411 | 0.404 | 0.414 | 0.004 | 0.410 | 0.406 | 108.8 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.406 | 0.405 | 0.410 | 0.002 | 0.407 | 0.406 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.868 | 0.866 | 0.886 | 0.011 | 0.873 | 0.891 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.5 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
