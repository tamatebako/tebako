# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.230 | 0.232 | 0.001 | 0.230 | 0.229 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.230 | 0.230 | 0.232 | 0.001 | 0.230 | 0.230 | 70.6 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.232 | 0.232 | 0.236 | 0.002 | 0.234 | 0.232 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.369 | 2.363 | 2.384 | 0.011 | 2.372 | 2.503 | 49.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.432 | 0.437 | 0.002 | 0.435 | 0.434 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.432 | 0.447 | 0.006 | 0.436 | 0.433 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.434 | 0.432 | 0.447 | 0.008 | 0.438 | 0.434 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.559 | 2.557 | 2.572 | 0.008 | 2.563 | 2.693 | 48.4 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.257 | 0.259 | 0.001 | 0.259 | 0.258 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.257 | 0.259 | 0.001 | 0.258 | 0.257 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.257 | 0.257 | 0.257 | 0.000 | 0.257 | 0.256 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.388 | 2.382 | 2.391 | 0.005 | 2.387 | 2.522 | 156.9 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.417 | 0.414 | 0.422 | 0.003 | 0.417 | 0.416 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.417 | 0.413 | 0.420 | 0.003 | 0.417 | 0.417 | 102.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.413 | 0.413 | 0.418 | 0.003 | 0.415 | 0.413 | 101.9 | 1.00× |
| lazy-ruby | 3 | 2.558 | 2.550 | 2.560 | 0.005 | 2.556 | 2.692 | 62.5 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.172 | 0.169 | 0.180 | 0.004 | 0.173 | 0.171 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.172 | 0.171 | 0.180 | 0.004 | 0.174 | 0.171 | 79.8 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.179 | 0.173 | 0.179 | 0.003 | 0.177 | 0.178 | 79.5 | 1.00× |
| lazy-ruby | 3 | 4.393 | 4.377 | 4.407 | 0.015 | 4.392 | 4.429 | 51.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.322 | 0.319 | 0.323 | 0.002 | 0.322 | 0.320 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.321 | 0.320 | 0.330 | 0.004 | 0.322 | 0.320 | 80.0 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.321 | 0.320 | 0.324 | 0.002 | 0.322 | 0.321 | 79.8 | 1.00× |
| lazy-ruby | 3 | 4.555 | 4.526 | 4.557 | 0.017 | 4.546 | 4.580 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.202 | 0.199 | 0.205 | 0.002 | 0.202 | 0.201 | 188.9 | 1.00× |
| lazy-ruby | 5 | 0.205 | 0.201 | 0.208 | 0.003 | 0.204 | 0.204 | 188.6 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.201 | 0.201 | 0.202 | 0.001 | 0.201 | 0.202 | 188.8 | 1.00× |
| lazy-ruby | 3 | 4.415 | 4.395 | 4.430 | 0.017 | 4.413 | 4.443 | 157.6 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.300 | 0.297 | 0.308 | 0.005 | 0.302 | 0.298 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.298 | 0.297 | 0.302 | 0.002 | 0.299 | 0.296 | 111.9 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.297 | 0.296 | 0.298 | 0.001 | 0.297 | 0.296 | 112.1 | 1.00× |
| lazy-ruby | 3 | 4.528 | 4.525 | 4.549 | 0.013 | 4.534 | 4.553 | 64.9 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.236 | 0.239 | 0.001 | 0.238 | 0.236 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.236 | 0.239 | 0.001 | 0.237 | 0.236 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.238 | 0.001 | 0.237 | 0.236 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.247 | 2.239 | 2.252 | 0.006 | 2.246 | 2.360 | 47.3 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.447 | 0.452 | 0.002 | 0.448 | 0.447 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.443 | 0.447 | 0.002 | 0.445 | 0.445 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.447 | 0.447 | 0.000 | 0.447 | 0.446 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.462 | 2.454 | 2.471 | 0.009 | 2.462 | 2.573 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.262 | 0.264 | 0.001 | 0.263 | 0.262 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.263 | 0.261 | 0.263 | 0.001 | 0.263 | 0.262 | 182.5 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.261 | 0.265 | 0.002 | 0.262 | 0.261 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.267 | 2.263 | 2.267 | 0.002 | 2.266 | 2.379 | 156.2 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.426 | 0.428 | 0.001 | 0.428 | 0.426 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.428 | 0.427 | 0.430 | 0.001 | 0.428 | 0.426 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.428 | 0.431 | 0.002 | 0.429 | 0.428 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.450 | 2.443 | 2.455 | 0.006 | 2.449 | 2.561 | 62.7 | 0.17× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.305 | 0.308 | 0.001 | 0.306 | 0.305 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.303 | 0.308 | 0.002 | 0.306 | 0.304 | 75.0 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.305 | 0.302 | 0.305 | 0.002 | 0.304 | 0.303 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.820 | 7.820 | 7.825 | 0.003 | 7.822 | 7.810 | 49.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.450 | 0.449 | 0.454 | 0.002 | 0.451 | 0.449 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.452 | 0.451 | 0.456 | 0.002 | 0.453 | 0.450 | 75.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.449 | 0.449 | 0.453 | 0.002 | 0.451 | 0.448 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.931 | 7.895 | 7.962 | 0.034 | 7.929 | 7.920 | 49.8 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.331 | 0.330 | 0.334 | 0.001 | 0.331 | 0.329 | 185.6 | 1.00× |
| lazy-ruby | 5 | 0.330 | 0.329 | 0.332 | 0.001 | 0.330 | 0.328 | 185.9 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.334 | 0.332 | 0.335 | 0.001 | 0.334 | 0.333 | 185.8 | 1.00× |
| lazy-ruby | 3 | 7.804 | 7.800 | 7.810 | 0.005 | 7.805 | 7.796 | 156.1 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.556 | 0.555 | 0.557 | 0.001 | 0.556 | 0.554 | 105.7 | 1.00× |
| lazy-ruby | 5 | 0.555 | 0.554 | 0.558 | 0.002 | 0.556 | 0.554 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.554 | 0.554 | 0.555 | 0.001 | 0.554 | 0.553 | 105.4 | 1.00× |
| lazy-ruby | 3 | 8.033 | 8.005 | 8.037 | 0.017 | 8.025 | 8.025 | 62.8 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.247 | 0.232 | 0.267 | 0.013 | 0.249 | 0.234 | 63.8 | 1.00× |
| lazy-ruby | 5 | 0.231 | 0.222 | 0.277 | 0.027 | 0.246 | 0.211 | 64.3 | 1.07× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.213 | 0.212 | 0.220 | 0.004 | 0.215 | 0.193 | 61.3 | 1.00× |
| lazy-ruby | 3 | 0.943 | 0.923 | 0.954 | 0.016 | 0.940 | 0.983 | 51.5 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.462 | 0.420 | 0.512 | 0.035 | 0.461 | 0.434 | 62.0 | 1.00× |
| lazy-ruby | 5 | 0.473 | 0.427 | 0.523 | 0.035 | 0.472 | 0.448 | 62.4 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.441 | 0.515 | 0.041 | 0.468 | 0.432 | 62.2 | 1.00× |
| lazy-ruby | 3 | 1.287 | 1.225 | 1.292 | 0.037 | 1.268 | 1.324 | 54.5 | 0.35× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.246 | 0.230 | 0.264 | 0.014 | 0.245 | 0.232 | 163.3 | 1.00× |
| lazy-ruby | 5 | 0.248 | 0.219 | 0.262 | 0.021 | 0.243 | 0.226 | 164.0 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.224 | 0.214 | 0.226 | 0.006 | 0.221 | 0.213 | 163.2 | 1.00× |
| lazy-ruby | 3 | 1.023 | 1.013 | 1.052 | 0.020 | 1.029 | 1.087 | 150.0 | 0.22× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.413 | 0.400 | 0.502 | 0.041 | 0.432 | 0.399 | 97.8 | 1.00× |
| lazy-ruby | 5 | 0.410 | 0.406 | 0.446 | 0.020 | 0.422 | 0.399 | 98.8 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.422 | 0.411 | 0.446 | 0.018 | 0.426 | 0.399 | 90.9 | 1.00× |
| lazy-ruby | 3 | 1.137 | 1.136 | 1.312 | 0.102 | 1.195 | 1.208 | 68.0 | 0.37× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.421 | 0.391 | 0.456 | 0.025 | 0.425 | 0.393 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.406 | 0.391 | 0.438 | 0.018 | 0.408 | 0.396 | 57.1 | 1.03× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.487 | 0.426 | 0.489 | 0.036 | 0.467 | 0.469 | 57.3 | 1.00× |
| lazy-ruby | 3 | 3.418 | 3.180 | 3.448 | 0.147 | 3.349 | 3.430 | 41.8 | 0.14× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.679 | 0.647 | 0.745 | 0.038 | 0.685 | 0.673 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.701 | 0.658 | 0.761 | 0.039 | 0.709 | 0.687 | 57.2 | 0.97× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.692 | 0.666 | 0.727 | 0.031 | 0.695 | 0.678 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.442 | 3.398 | 3.469 | 0.036 | 3.436 | 3.538 | 42.9 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.392 | 0.504 | 0.049 | 0.440 | 0.418 | 141.9 | 1.00× |
| lazy-ruby | 5 | 0.452 | 0.392 | 0.553 | 0.067 | 0.462 | 0.441 | 141.9 | 0.95× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.395 | 0.389 | 0.424 | 0.019 | 0.403 | 0.385 | 141.8 | 1.00× |
| lazy-ruby | 3 | 3.105 | 3.097 | 3.974 | 0.504 | 3.392 | 3.185 | 126.8 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.742 | 0.692 | 0.805 | 0.040 | 0.745 | 0.724 | 82.8 | 1.00× |
| lazy-ruby | 5 | 0.723 | 0.700 | 0.746 | 0.021 | 0.723 | 0.709 | 82.8 | 1.03× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.669 | 0.665 | 0.729 | 0.036 | 0.688 | 0.659 | 83.0 | 1.00× |
| lazy-ruby | 3 | 3.494 | 3.486 | 3.826 | 0.194 | 3.602 | 3.603 | 47.0 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.99

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.182 | 0.180 | 0.190 | 0.004 | 0.183 | 0.172 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.183 | 0.183 | 0.187 | 0.002 | 0.184 | 0.188 | 68.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.183 | 0.182 | 0.183 | 0.001 | 0.183 | 0.172 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.621 | 0.617 | 0.637 | 0.010 | 0.625 | 0.672 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.322 | 0.316 | 0.329 | 0.005 | 0.323 | 0.328 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.309 | 0.308 | 0.311 | 0.001 | 0.309 | 0.312 | 68.3 | 1.04× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.320 | 0.316 | 0.327 | 0.006 | 0.321 | 0.312 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.737 | 0.735 | 0.742 | 0.003 | 0.738 | 0.766 | 58.8 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.224 | 0.223 | 0.233 | 0.004 | 0.226 | 0.219 | 109.2 | 1.00× |
| lazy-ruby | 5 | 0.225 | 0.224 | 0.229 | 0.002 | 0.226 | 0.219 | 109.3 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.225 | 0.223 | 0.231 | 0.005 | 0.226 | 0.234 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.663 | 0.657 | 0.668 | 0.006 | 0.663 | 0.688 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.381 | 0.375 | 0.385 | 0.004 | 0.380 | 0.375 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.380 | 0.372 | 0.384 | 0.005 | 0.378 | 0.375 | 108.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.372 | 0.371 | 0.382 | 0.006 | 0.375 | 0.359 | 109.2 | 1.00× |
| lazy-ruby | 3 | 0.803 | 0.799 | 0.803 | 0.002 | 0.802 | 0.812 | 82.9 | 0.46× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
