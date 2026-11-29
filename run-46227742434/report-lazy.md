# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.224 | 0.230 | 0.003 | 0.228 | 0.229 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.230 | 0.228 | 0.232 | 0.002 | 0.230 | 0.228 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.225 | 0.224 | 0.226 | 0.001 | 0.225 | 0.223 | 70.7 | 1.00× |
| lazy-ruby | 3 | 2.342 | 2.335 | 2.355 | 0.010 | 2.344 | 2.475 | 49.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.428 | 0.447 | 0.007 | 0.435 | 0.433 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.432 | 0.434 | 0.001 | 0.433 | 0.433 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.428 | 0.434 | 0.003 | 0.431 | 0.430 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.582 | 2.539 | 2.583 | 0.025 | 2.568 | 2.715 | 49.3 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.255 | 0.255 | 0.257 | 0.001 | 0.255 | 0.254 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.255 | 0.254 | 0.255 | 0.001 | 0.255 | 0.254 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.255 | 0.255 | 0.000 | 0.255 | 0.254 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.382 | 2.367 | 2.393 | 0.013 | 2.381 | 2.517 | 156.6 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.411 | 0.407 | 0.411 | 0.002 | 0.410 | 0.409 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.409 | 0.408 | 0.411 | 0.001 | 0.409 | 0.409 | 102.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.412 | 0.409 | 0.413 | 0.002 | 0.411 | 0.409 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.540 | 2.537 | 2.541 | 0.002 | 2.539 | 2.675 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.187 | 0.187 | 0.192 | 0.002 | 0.189 | 0.186 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.190 | 0.187 | 0.192 | 0.002 | 0.189 | 0.188 | 79.8 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.187 | 0.192 | 0.002 | 0.189 | 0.188 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.510 | 4.486 | 4.539 | 0.027 | 4.512 | 4.550 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.293 | 0.289 | 0.296 | 0.003 | 0.293 | 0.292 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.289 | 0.287 | 0.298 | 0.004 | 0.291 | 0.287 | 79.8 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.299 | 0.291 | 0.343 | 0.028 | 0.311 | 0.298 | 79.9 | 1.00× |
| lazy-ruby | 3 | 4.601 | 4.547 | 4.603 | 0.032 | 4.584 | 4.641 | 51.4 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.221 | 0.214 | 0.232 | 0.007 | 0.222 | 0.220 | 189.0 | 1.00× |
| lazy-ruby | 5 | 0.223 | 0.216 | 0.224 | 0.003 | 0.221 | 0.222 | 188.7 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.219 | 0.215 | 0.222 | 0.004 | 0.219 | 0.217 | 188.7 | 1.00× |
| lazy-ruby | 3 | 4.519 | 4.475 | 4.564 | 0.044 | 4.520 | 4.586 | 157.9 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.326 | 0.322 | 0.327 | 0.002 | 0.325 | 0.324 | 112.1 | 1.00× |
| lazy-ruby | 5 | 0.327 | 0.323 | 0.382 | 0.025 | 0.338 | 0.326 | 111.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.324 | 0.320 | 0.331 | 0.005 | 0.325 | 0.324 | 112.1 | 1.00× |
| lazy-ruby | 3 | 4.640 | 4.601 | 4.680 | 0.040 | 4.641 | 4.702 | 64.3 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.236 | 0.238 | 0.001 | 0.237 | 0.236 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.234 | 0.241 | 0.002 | 0.238 | 0.237 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.238 | 0.238 | 0.241 | 0.001 | 0.239 | 0.237 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.249 | 2.244 | 2.264 | 0.010 | 2.253 | 2.361 | 47.3 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.442 | 0.447 | 0.002 | 0.446 | 0.445 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.441 | 0.451 | 0.004 | 0.446 | 0.444 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.442 | 0.446 | 0.002 | 0.445 | 0.444 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.454 | 2.452 | 2.467 | 0.008 | 2.458 | 2.568 | 47.2 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.263 | 0.001 | 0.262 | 0.261 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.263 | 0.261 | 0.266 | 0.002 | 0.263 | 0.262 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.265 | 0.264 | 0.284 | 0.012 | 0.271 | 0.265 | 182.5 | 1.00× |
| lazy-ruby | 3 | 2.274 | 2.268 | 2.284 | 0.008 | 2.275 | 2.387 | 156.4 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.424 | 0.430 | 0.002 | 0.428 | 0.426 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.427 | 0.426 | 0.430 | 0.002 | 0.427 | 0.425 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.426 | 0.432 | 0.003 | 0.429 | 0.427 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.427 | 2.422 | 2.450 | 0.015 | 2.433 | 2.539 | 62.9 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.398 | 0.395 | 0.399 | 0.001 | 0.398 | 0.395 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.397 | 0.396 | 0.401 | 0.002 | 0.398 | 0.396 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.400 | 0.398 | 0.404 | 0.003 | 0.401 | 0.400 | 75.4 | 1.00× |
| lazy-ruby | 3 | 10.100 | 10.054 | 10.114 | 0.032 | 10.090 | 10.079 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.589 | 0.587 | 0.600 | 0.005 | 0.591 | 0.588 | 75.4 | 1.00× |
| lazy-ruby | 5 | 0.588 | 0.587 | 0.592 | 0.002 | 0.589 | 0.587 | 75.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.590 | 0.588 | 0.596 | 0.004 | 0.591 | 0.589 | 75.0 | 1.00× |
| lazy-ruby | 3 | 10.265 | 10.259 | 10.267 | 0.004 | 10.264 | 10.245 | 49.8 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.433 | 0.429 | 0.436 | 0.003 | 0.432 | 0.432 | 185.4 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.431 | 0.436 | 0.002 | 0.434 | 0.432 | 185.5 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.429 | 0.427 | 0.431 | 0.002 | 0.429 | 0.427 | 185.6 | 1.00× |
| lazy-ruby | 3 | 10.155 | 10.151 | 10.156 | 0.003 | 10.154 | 10.139 | 155.9 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.729 | 0.726 | 0.735 | 0.003 | 0.730 | 0.728 | 105.3 | 1.00× |
| lazy-ruby | 5 | 0.732 | 0.728 | 0.735 | 0.003 | 0.731 | 0.730 | 105.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.729 | 0.728 | 0.738 | 0.006 | 0.732 | 0.728 | 105.4 | 1.00× |
| lazy-ruby | 3 | 10.450 | 10.398 | 10.480 | 0.041 | 10.442 | 10.432 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261123.0558.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.252 | 0.224 | 0.310 | 0.033 | 0.256 | 0.234 | 61.6 | 1.00× |
| lazy-ruby | 5 | 0.220 | 0.205 | 0.264 | 0.024 | 0.228 | 0.211 | 61.7 | 1.14× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.236 | 0.270 | 0.017 | 0.253 | 0.234 | 64.2 | 1.00× |
| lazy-ruby | 3 | 1.019 | 1.010 | 1.057 | 0.025 | 1.029 | 1.092 | 49.1 | 0.25× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.429 | 0.395 | 0.444 | 0.019 | 0.427 | 0.417 | 62.3 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.395 | 0.491 | 0.036 | 0.433 | 0.414 | 61.8 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.391 | 0.381 | 0.410 | 0.015 | 0.394 | 0.385 | 63.1 | 1.00× |
| lazy-ruby | 3 | 1.073 | 1.065 | 1.106 | 0.022 | 1.082 | 1.132 | 50.7 | 0.36× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.237 | 0.223 | 0.261 | 0.017 | 0.240 | 0.221 | 164.7 | 1.00× |
| lazy-ruby | 5 | 0.226 | 0.218 | 0.258 | 0.016 | 0.231 | 0.211 | 163.5 | 1.05× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.250 | 0.221 | 0.290 | 0.035 | 0.254 | 0.229 | 162.3 | 1.00× |
| lazy-ruby | 3 | 1.271 | 1.125 | 1.324 | 0.103 | 1.240 | 1.358 | 148.0 | 0.20× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.539 | 0.519 | 0.571 | 0.021 | 0.540 | 0.513 | 96.3 | 1.00× |
| lazy-ruby | 5 | 0.510 | 0.491 | 0.562 | 0.028 | 0.521 | 0.488 | 93.5 | 1.06× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.515 | 0.496 | 0.557 | 0.031 | 0.523 | 0.501 | 92.7 | 1.00× |
| lazy-ruby | 3 | 1.401 | 1.318 | 1.416 | 0.053 | 1.378 | 1.480 | 65.0 | 0.37× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.394 | 0.370 | 0.462 | 0.037 | 0.402 | 0.374 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.413 | 0.365 | 0.517 | 0.057 | 0.421 | 0.402 | 57.2 | 0.96× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.433 | 0.423 | 0.454 | 0.016 | 0.437 | 0.425 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.386 | 3.315 | 3.793 | 0.258 | 3.498 | 3.430 | 42.8 | 0.13× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.759 | 0.728 | 0.790 | 0.023 | 0.756 | 0.746 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.759 | 0.726 | 0.774 | 0.020 | 0.750 | 0.743 | 57.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.730 | 0.708 | 0.744 | 0.018 | 0.727 | 0.712 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.717 | 3.692 | 3.724 | 0.017 | 3.711 | 3.807 | 43.0 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.410 | 0.398 | 0.430 | 0.013 | 0.414 | 0.394 | 142.0 | 1.00× |
| lazy-ruby | 5 | 0.405 | 0.401 | 0.461 | 0.026 | 0.419 | 0.394 | 141.8 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.408 | 0.408 | 0.413 | 0.003 | 0.410 | 0.396 | 141.8 | 1.00× |
| lazy-ruby | 3 | 3.232 | 3.202 | 3.292 | 0.046 | 3.242 | 3.338 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.654 | 0.651 | 0.727 | 0.032 | 0.670 | 0.647 | 82.6 | 1.00× |
| lazy-ruby | 5 | 0.660 | 0.656 | 0.671 | 0.007 | 0.663 | 0.649 | 82.8 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.653 | 0.653 | 0.660 | 0.004 | 0.656 | 0.646 | 83.0 | 1.00× |
| lazy-ruby | 3 | 3.533 | 3.436 | 3.564 | 0.067 | 3.511 | 3.624 | 46.9 | 0.18× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261123.321.1
Versions: tebako 2.8.87

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.232 | 0.231 | 0.234 | 0.001 | 0.232 | 0.250 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.237 | 0.236 | 0.246 | 0.004 | 0.238 | 0.234 | 68.3 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.235 | 0.235 | 0.239 | 0.002 | 0.236 | 0.234 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.807 | 0.805 | 0.817 | 0.007 | 0.810 | 0.844 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.455 | 0.450 | 0.468 | 0.008 | 0.457 | 0.453 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.457 | 0.468 | 0.005 | 0.459 | 0.453 | 68.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.467 | 0.464 | 0.491 | 0.015 | 0.474 | 0.469 | 68.4 | 1.00× |
| lazy-ruby | 3 | 1.025 | 1.024 | 1.037 | 0.007 | 1.029 | 1.031 | 58.8 | 0.46× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.283 | 0.281 | 0.283 | 0.001 | 0.282 | 0.281 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.287 | 0.281 | 0.291 | 0.004 | 0.286 | 0.281 | 108.8 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.283 | 0.282 | 0.285 | 0.001 | 0.283 | 0.281 | 109.6 | 1.00× |
| lazy-ruby | 3 | 0.851 | 0.849 | 0.856 | 0.003 | 0.852 | 0.875 | 100.5 | 0.33× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.498 | 0.497 | 0.520 | 0.010 | 0.504 | 0.500 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.499 | 0.498 | 0.507 | 0.004 | 0.501 | 0.500 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.502 | 0.501 | 0.505 | 0.002 | 0.503 | 0.500 | 109.0 | 1.00× |
| lazy-ruby | 3 | 1.065 | 1.063 | 1.067 | 0.002 | 1.065 | 1.094 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
