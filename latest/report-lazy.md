# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.233 | 0.228 | 0.238 | 0.004 | 0.233 | 0.232 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.230 | 0.238 | 0.003 | 0.235 | 0.235 | 70.5 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.234 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.364 | 2.361 | 2.370 | 0.004 | 2.365 | 2.498 | 48.4 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.438 | 0.434 | 0.449 | 0.006 | 0.439 | 0.437 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.436 | 0.434 | 0.442 | 0.004 | 0.438 | 0.436 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.432 | 0.432 | 0.000 | 0.432 | 0.431 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.573 | 2.554 | 2.586 | 0.016 | 2.571 | 2.707 | 49.3 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.265 | 0.002 | 0.263 | 0.262 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.263 | 0.261 | 0.264 | 0.001 | 0.263 | 0.262 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.265 | 0.261 | 0.265 | 0.002 | 0.264 | 0.264 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.403 | 2.394 | 2.421 | 0.013 | 2.406 | 2.530 | 158.6 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.418 | 0.415 | 0.424 | 0.003 | 0.419 | 0.417 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.415 | 0.424 | 0.004 | 0.418 | 0.416 | 102.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.411 | 0.409 | 0.413 | 0.002 | 0.411 | 0.409 | 102.1 | 1.00× |
| lazy-ruby | 3 | 2.562 | 2.550 | 2.564 | 0.008 | 2.558 | 2.696 | 62.1 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.228 | 0.226 | 0.230 | 0.001 | 0.228 | 0.227 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.226 | 0.230 | 0.002 | 0.227 | 0.226 | 79.9 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.230 | 0.228 | 0.230 | 0.001 | 0.229 | 0.228 | 79.7 | 1.00× |
| lazy-ruby | 3 | 5.327 | 5.322 | 5.383 | 0.034 | 5.344 | 5.375 | 51.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.393 | 0.391 | 0.397 | 0.002 | 0.393 | 0.392 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.397 | 0.393 | 0.416 | 0.010 | 0.399 | 0.395 | 80.0 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.393 | 0.391 | 0.395 | 0.002 | 0.393 | 0.392 | 79.9 | 1.00× |
| lazy-ruby | 3 | 5.490 | 5.403 | 5.564 | 0.080 | 5.486 | 5.539 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.261 | 0.259 | 0.263 | 0.002 | 0.261 | 0.261 | 188.7 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.257 | 0.264 | 0.003 | 0.261 | 0.260 | 188.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.261 | 0.262 | 0.000 | 0.262 | 0.261 | 188.5 | 1.00× |
| lazy-ruby | 3 | 5.367 | 5.274 | 5.381 | 0.058 | 5.341 | 5.420 | 157.9 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.393 | 0.393 | 0.396 | 0.001 | 0.393 | 0.392 | 111.8 | 1.00× |
| lazy-ruby | 5 | 0.391 | 0.391 | 0.399 | 0.004 | 0.393 | 0.390 | 112.1 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.392 | 0.389 | 0.397 | 0.004 | 0.392 | 0.391 | 112.0 | 1.00× |
| lazy-ruby | 3 | 5.594 | 5.442 | 5.621 | 0.097 | 5.553 | 5.643 | 65.0 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.231 | 0.229 | 0.234 | 0.002 | 0.231 | 0.230 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.230 | 0.228 | 0.232 | 0.002 | 0.230 | 0.229 | 72.2 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.234 | 0.232 | 0.234 | 0.001 | 0.233 | 0.232 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.233 | 2.226 | 2.234 | 0.005 | 2.231 | 2.346 | 47.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.438 | 0.438 | 0.440 | 0.001 | 0.439 | 0.438 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.438 | 0.438 | 0.442 | 0.002 | 0.439 | 0.438 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.444 | 0.440 | 0.444 | 0.002 | 0.443 | 0.442 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.437 | 2.432 | 2.437 | 0.003 | 2.435 | 2.549 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.257 | 0.255 | 0.261 | 0.002 | 0.257 | 0.256 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.257 | 0.255 | 0.259 | 0.002 | 0.256 | 0.255 | 182.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.254 | 0.257 | 0.001 | 0.255 | 0.254 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.247 | 2.247 | 2.256 | 0.005 | 2.250 | 2.361 | 156.1 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.424 | 0.422 | 0.426 | 0.002 | 0.424 | 0.422 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.423 | 0.421 | 0.426 | 0.002 | 0.424 | 0.422 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.422 | 0.421 | 0.423 | 0.001 | 0.422 | 0.420 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.431 | 2.416 | 2.449 | 0.016 | 2.432 | 2.542 | 62.6 | 0.17× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.309 | 0.304 | 0.311 | 0.003 | 0.308 | 0.307 | 74.9 | 1.00× |
| lazy-ruby | 5 | 0.309 | 0.307 | 0.311 | 0.002 | 0.309 | 0.307 | 74.9 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.310 | 0.309 | 0.310 | 0.001 | 0.310 | 0.308 | 75.0 | 1.00× |
| lazy-ruby | 3 | 7.836 | 7.831 | 7.850 | 0.010 | 7.839 | 7.821 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.454 | 0.460 | 0.002 | 0.456 | 0.455 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.453 | 0.457 | 0.001 | 0.455 | 0.453 | 75.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.456 | 0.454 | 0.457 | 0.002 | 0.456 | 0.455 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.987 | 7.985 | 8.018 | 0.019 | 7.997 | 7.975 | 49.6 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.336 | 0.335 | 0.340 | 0.002 | 0.337 | 0.336 | 185.4 | 1.00× |
| lazy-ruby | 5 | 0.336 | 0.332 | 0.338 | 0.002 | 0.336 | 0.335 | 185.8 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.335 | 0.333 | 0.337 | 0.002 | 0.335 | 0.333 | 185.9 | 1.00× |
| lazy-ruby | 3 | 7.859 | 7.850 | 7.861 | 0.006 | 7.857 | 7.847 | 155.8 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.563 | 0.562 | 0.566 | 0.002 | 0.564 | 0.562 | 105.1 | 1.00× |
| lazy-ruby | 5 | 0.563 | 0.561 | 0.566 | 0.002 | 0.563 | 0.562 | 105.5 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.559 | 0.559 | 0.563 | 0.002 | 0.560 | 0.558 | 105.5 | 1.00× |
| lazy-ruby | 3 | 8.087 | 8.072 | 8.114 | 0.021 | 8.091 | 8.077 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.223 | 0.209 | 0.432 | 0.095 | 0.262 | 0.212 | 62.5 | 1.00× |
| lazy-ruby | 5 | 0.219 | 0.202 | 0.247 | 0.017 | 0.220 | 0.202 | 63.7 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.194 | 0.189 | 0.201 | 0.006 | 0.195 | 0.186 | 63.9 | 1.00× |
| lazy-ruby | 3 | 0.912 | 0.896 | 0.965 | 0.036 | 0.924 | 0.963 | 50.9 | 0.21× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.426 | 0.402 | 0.445 | 0.018 | 0.421 | 0.405 | 62.4 | 1.00× |
| lazy-ruby | 5 | 0.415 | 0.398 | 0.434 | 0.013 | 0.414 | 0.396 | 64.0 | 1.03× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.411 | 0.424 | 0.006 | 0.418 | 0.407 | 62.2 | 1.00× |
| lazy-ruby | 3 | 1.169 | 1.153 | 1.374 | 0.123 | 1.232 | 1.238 | 51.2 | 0.36× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.224 | 0.214 | 0.242 | 0.011 | 0.227 | 0.209 | 163.3 | 1.00× |
| lazy-ruby | 5 | 0.233 | 0.226 | 0.242 | 0.006 | 0.233 | 0.214 | 162.5 | 0.96× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.244 | 0.200 | 0.286 | 0.043 | 0.243 | 0.223 | 164.6 | 1.00× |
| lazy-ruby | 3 | 1.052 | 1.021 | 1.092 | 0.036 | 1.055 | 1.148 | 147.5 | 0.23× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.471 | 0.386 | 0.535 | 0.059 | 0.462 | 0.428 | 90.8 | 1.00× |
| lazy-ruby | 5 | 0.456 | 0.410 | 0.549 | 0.052 | 0.462 | 0.435 | 92.6 | 1.03× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.391 | 0.390 | 0.398 | 0.004 | 0.393 | 0.370 | 91.4 | 1.00× |
| lazy-ruby | 3 | 1.156 | 1.120 | 1.158 | 0.021 | 1.145 | 1.217 | 66.1 | 0.34× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.370 | 0.344 | 0.472 | 0.065 | 0.400 | 0.361 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.352 | 0.333 | 0.409 | 0.028 | 0.361 | 0.345 | 57.3 | 1.05× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.361 | 0.357 | 0.375 | 0.010 | 0.364 | 0.354 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.102 | 2.943 | 3.273 | 0.165 | 3.106 | 3.207 | 42.8 | 0.12× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.710 | 0.683 | 0.798 | 0.046 | 0.721 | 0.698 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.714 | 0.683 | 0.741 | 0.022 | 0.711 | 0.705 | 57.0 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.692 | 0.677 | 0.703 | 0.013 | 0.691 | 0.680 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.561 | 3.441 | 3.736 | 0.148 | 3.579 | 3.669 | 42.7 | 0.19× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.402 | 0.372 | 0.431 | 0.022 | 0.400 | 0.394 | 141.6 | 1.00× |
| lazy-ruby | 5 | 0.390 | 0.370 | 0.393 | 0.009 | 0.386 | 0.380 | 141.7 | 1.03× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.399 | 0.392 | 0.403 | 0.006 | 0.398 | 0.387 | 141.6 | 1.00× |
| lazy-ruby | 3 | 3.213 | 3.086 | 3.223 | 0.076 | 3.174 | 3.319 | 126.8 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.615 | 0.608 | 0.643 | 0.015 | 0.623 | 0.609 | 82.9 | 1.00× |
| lazy-ruby | 5 | 0.644 | 0.631 | 0.702 | 0.029 | 0.652 | 0.632 | 82.9 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.698 | 0.675 | 0.798 | 0.065 | 0.723 | 0.688 | 83.2 | 1.00× |
| lazy-ruby | 3 | 3.435 | 3.377 | 3.457 | 0.041 | 3.423 | 3.528 | 47.0 | 0.20× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.93

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.245 | 0.241 | 0.247 | 0.002 | 0.245 | 0.234 | 68.1 | 1.00× |
| lazy-ruby | 5 | 0.245 | 0.243 | 0.258 | 0.006 | 0.247 | 0.250 | 68.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.253 | 0.245 | 0.258 | 0.006 | 0.252 | 0.250 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.833 | 0.827 | 0.834 | 0.004 | 0.831 | 0.844 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.472 | 0.467 | 0.478 | 0.004 | 0.472 | 0.469 | 68.1 | 1.00× |
| lazy-ruby | 5 | 0.476 | 0.466 | 0.484 | 0.008 | 0.475 | 0.484 | 68.3 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.470 | 0.467 | 0.479 | 0.007 | 0.472 | 0.453 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.055 | 1.041 | 1.063 | 0.011 | 1.053 | 1.062 | 58.8 | 0.45× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.308 | 0.305 | 0.311 | 0.002 | 0.308 | 0.312 | 108.6 | 1.00× |
| lazy-ruby | 5 | 0.304 | 0.297 | 0.313 | 0.006 | 0.304 | 0.297 | 109.3 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.304 | 0.298 | 0.305 | 0.004 | 0.302 | 0.297 | 109.6 | 1.00× |
| lazy-ruby | 3 | 0.877 | 0.872 | 0.882 | 0.005 | 0.877 | 0.891 | 100.8 | 0.35× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.517 | 0.514 | 0.524 | 0.004 | 0.518 | 0.516 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.526 | 0.520 | 0.528 | 0.003 | 0.524 | 0.531 | 109.0 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.523 | 0.521 | 0.523 | 0.001 | 0.522 | 0.531 | 109.1 | 1.00× |
| lazy-ruby | 3 | 1.107 | 1.099 | 1.108 | 0.005 | 1.105 | 1.109 | 83.0 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
