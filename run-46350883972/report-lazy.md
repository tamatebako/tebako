# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.228 | 0.232 | 0.002 | 0.230 | 0.229 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.232 | 0.230 | 0.232 | 0.001 | 0.231 | 0.230 | 70.5 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.232 | 0.230 | 0.233 | 0.001 | 0.231 | 0.230 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.366 | 2.366 | 2.380 | 0.008 | 2.370 | 2.500 | 49.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.430 | 0.437 | 0.002 | 0.434 | 0.433 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.433 | 0.445 | 0.005 | 0.436 | 0.433 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.434 | 0.432 | 0.437 | 0.002 | 0.434 | 0.432 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.567 | 2.557 | 2.579 | 0.011 | 2.567 | 2.701 | 49.3 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.257 | 0.255 | 0.258 | 0.001 | 0.257 | 0.257 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.257 | 0.257 | 0.260 | 0.002 | 0.258 | 0.257 | 180.1 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.257 | 0.259 | 0.001 | 0.259 | 0.258 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.380 | 2.372 | 2.395 | 0.011 | 2.382 | 2.518 | 155.4 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.418 | 0.414 | 0.420 | 0.003 | 0.417 | 0.416 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.414 | 0.414 | 0.415 | 0.001 | 0.414 | 0.414 | 102.1 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.413 | 0.412 | 0.414 | 0.001 | 0.413 | 0.411 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.547 | 2.547 | 2.563 | 0.009 | 2.552 | 2.681 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.281 | 0.279 | 0.289 | 0.004 | 0.283 | 0.280 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.283 | 0.280 | 0.287 | 0.003 | 0.283 | 0.282 | 79.6 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.285 | 0.284 | 0.286 | 0.001 | 0.285 | 0.284 | 79.9 | 1.00× |
| lazy-ruby | 3 | 6.805 | 6.801 | 6.850 | 0.027 | 6.818 | 6.863 | 51.2 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.501 | 0.500 | 0.510 | 0.004 | 0.503 | 0.500 | 80.1 | 1.00× |
| lazy-ruby | 5 | 0.502 | 0.499 | 0.505 | 0.002 | 0.502 | 0.501 | 79.7 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.502 | 0.502 | 0.503 | 0.001 | 0.502 | 0.502 | 79.6 | 1.00× |
| lazy-ruby | 3 | 7.058 | 7.027 | 7.060 | 0.019 | 7.048 | 7.117 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.319 | 0.318 | 0.326 | 0.003 | 0.320 | 0.318 | 187.8 | 1.00× |
| lazy-ruby | 5 | 0.319 | 0.313 | 0.322 | 0.004 | 0.319 | 0.319 | 188.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.317 | 0.315 | 0.322 | 0.003 | 0.318 | 0.316 | 188.2 | 1.00× |
| lazy-ruby | 3 | 6.870 | 6.838 | 6.927 | 0.045 | 6.879 | 6.931 | 157.4 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.485 | 0.483 | 0.489 | 0.002 | 0.485 | 0.483 | 111.7 | 1.00× |
| lazy-ruby | 5 | 0.484 | 0.480 | 0.489 | 0.003 | 0.484 | 0.483 | 111.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.487 | 0.483 | 0.489 | 0.003 | 0.486 | 0.486 | 111.6 | 1.00× |
| lazy-ruby | 3 | 7.002 | 6.967 | 7.076 | 0.056 | 7.015 | 7.064 | 64.5 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.237 | 0.234 | 0.238 | 0.002 | 0.237 | 0.235 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.230 | 0.236 | 0.003 | 0.235 | 0.234 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.235 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.248 | 2.230 | 2.256 | 0.013 | 2.244 | 2.357 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.443 | 0.447 | 0.002 | 0.446 | 0.445 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.443 | 0.447 | 0.002 | 0.445 | 0.443 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.443 | 0.443 | 0.445 | 0.001 | 0.443 | 0.441 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.452 | 2.451 | 2.470 | 0.010 | 2.458 | 2.564 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.261 | 0.259 | 0.263 | 0.001 | 0.261 | 0.260 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.259 | 0.263 | 0.001 | 0.261 | 0.260 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.263 | 0.263 | 0.264 | 0.000 | 0.263 | 0.263 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.263 | 2.256 | 2.268 | 0.006 | 2.262 | 2.376 | 156.1 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.426 | 0.430 | 0.002 | 0.428 | 0.426 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.428 | 0.426 | 0.430 | 0.002 | 0.428 | 0.426 | 101.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.424 | 0.430 | 0.003 | 0.427 | 0.426 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.449 | 2.448 | 2.449 | 0.000 | 2.449 | 2.560 | 62.6 | 0.17× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.305 | 0.310 | 0.002 | 0.307 | 0.305 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.306 | 0.311 | 0.002 | 0.307 | 0.305 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.307 | 0.307 | 0.308 | 0.001 | 0.307 | 0.306 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.810 | 7.802 | 7.825 | 0.012 | 7.812 | 7.824 | 49.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.455 | 0.453 | 0.457 | 0.002 | 0.455 | 0.453 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.453 | 0.455 | 0.001 | 0.454 | 0.452 | 75.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.455 | 0.454 | 0.455 | 0.001 | 0.455 | 0.454 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.957 | 7.948 | 7.986 | 0.020 | 7.964 | 7.942 | 49.5 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.334 | 0.331 | 0.340 | 0.003 | 0.335 | 0.334 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.331 | 0.336 | 0.002 | 0.333 | 0.334 | 185.8 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.335 | 0.334 | 0.337 | 0.002 | 0.335 | 0.334 | 185.5 | 1.00× |
| lazy-ruby | 3 | 7.809 | 7.802 | 7.855 | 0.029 | 7.822 | 7.796 | 156.3 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.565 | 0.559 | 0.570 | 0.005 | 0.564 | 0.564 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.562 | 0.561 | 0.567 | 0.002 | 0.563 | 0.560 | 105.3 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.560 | 0.558 | 0.563 | 0.002 | 0.561 | 0.559 | 105.1 | 1.00× |
| lazy-ruby | 3 | 8.094 | 8.041 | 8.113 | 0.037 | 8.083 | 8.099 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261123.0558.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.255 | 0.237 | 0.265 | 0.012 | 0.255 | 0.244 | 62.5 | 1.00× |
| lazy-ruby | 5 | 0.249 | 0.224 | 0.301 | 0.029 | 0.257 | 0.238 | 62.3 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.223 | 0.263 | 0.021 | 0.240 | 0.218 | 61.8 | 1.00× |
| lazy-ruby | 3 | 1.026 | 0.976 | 1.276 | 0.161 | 1.093 | 1.080 | 52.4 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.474 | 0.442 | 0.496 | 0.021 | 0.470 | 0.461 | 63.0 | 1.00× |
| lazy-ruby | 5 | 0.472 | 0.434 | 0.476 | 0.018 | 0.464 | 0.454 | 61.8 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.482 | 0.479 | 0.509 | 0.017 | 0.490 | 0.460 | 61.7 | 1.00× |
| lazy-ruby | 3 | 1.284 | 1.237 | 1.345 | 0.054 | 1.289 | 1.378 | 53.7 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.211 | 0.205 | 0.252 | 0.019 | 0.218 | 0.193 | 164.2 | 1.00× |
| lazy-ruby | 5 | 0.217 | 0.197 | 0.238 | 0.016 | 0.216 | 0.194 | 164.2 | 0.97× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.214 | 0.210 | 0.219 | 0.005 | 0.214 | 0.199 | 164.5 | 1.00× |
| lazy-ruby | 3 | 0.841 | 0.835 | 0.860 | 0.013 | 0.845 | 0.890 | 151.2 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.367 | 0.361 | 0.402 | 0.016 | 0.373 | 0.350 | 92.6 | 1.00× |
| lazy-ruby | 5 | 0.387 | 0.365 | 0.412 | 0.018 | 0.388 | 0.363 | 97.5 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.379 | 0.378 | 0.401 | 0.013 | 0.386 | 0.371 | 90.5 | 1.00× |
| lazy-ruby | 3 | 1.086 | 1.061 | 1.115 | 0.027 | 1.087 | 1.143 | 62.4 | 0.35× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.336 | 0.333 | 0.346 | 0.006 | 0.339 | 0.330 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.324 | 0.341 | 0.006 | 0.334 | 0.327 | 57.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.335 | 0.333 | 0.342 | 0.004 | 0.337 | 0.326 | 57.4 | 1.00× |
| lazy-ruby | 3 | 3.045 | 2.965 | 3.110 | 0.073 | 3.040 | 3.149 | 43.1 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.693 | 0.669 | 0.731 | 0.024 | 0.693 | 0.681 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.698 | 0.677 | 0.703 | 0.011 | 0.694 | 0.686 | 57.3 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.677 | 0.673 | 0.681 | 0.004 | 0.677 | 0.667 | 57.0 | 1.00× |
| lazy-ruby | 3 | 3.584 | 3.581 | 3.919 | 0.194 | 3.695 | 3.679 | 42.9 | 0.19× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.380 | 0.371 | 0.387 | 0.006 | 0.378 | 0.366 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.379 | 0.372 | 0.397 | 0.010 | 0.381 | 0.366 | 141.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.380 | 0.374 | 0.393 | 0.010 | 0.382 | 0.370 | 141.9 | 1.00× |
| lazy-ruby | 3 | 3.132 | 2.987 | 3.170 | 0.097 | 3.096 | 3.224 | 126.9 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.626 | 0.603 | 0.687 | 0.032 | 0.636 | 0.613 | 82.8 | 1.00× |
| lazy-ruby | 5 | 0.640 | 0.613 | 0.747 | 0.054 | 0.653 | 0.624 | 83.2 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.622 | 0.615 | 0.638 | 0.012 | 0.625 | 0.613 | 82.9 | 1.00× |
| lazy-ruby | 3 | 3.422 | 3.377 | 3.469 | 0.046 | 3.423 | 3.530 | 46.7 | 0.18× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261123.321.1
Versions: tebako 2.8.88

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.169 | 0.166 | 0.172 | 0.002 | 0.169 | 0.172 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.169 | 0.166 | 0.175 | 0.003 | 0.169 | 0.172 | 68.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.169 | 0.167 | 0.171 | 0.002 | 0.169 | 0.172 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.571 | 0.564 | 0.578 | 0.007 | 0.571 | 0.594 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.291 | 0.287 | 0.293 | 0.002 | 0.291 | 0.281 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.273 | 0.271 | 0.280 | 0.004 | 0.274 | 0.266 | 68.3 | 1.06× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.288 | 0.283 | 0.288 | 0.003 | 0.286 | 0.281 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.668 | 0.659 | 0.669 | 0.005 | 0.665 | 0.672 | 58.8 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.211 | 0.206 | 0.213 | 0.003 | 0.210 | 0.203 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.210 | 0.207 | 0.214 | 0.003 | 0.210 | 0.203 | 108.9 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.215 | 0.206 | 0.223 | 0.008 | 0.215 | 0.203 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.600 | 0.592 | 0.603 | 0.006 | 0.598 | 0.609 | 100.0 | 0.36× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.344 | 0.342 | 0.351 | 0.004 | 0.345 | 0.344 | 109.0 | 1.00× |
| lazy-ruby | 5 | 0.349 | 0.343 | 0.378 | 0.014 | 0.354 | 0.344 | 108.9 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.360 | 0.343 | 0.370 | 0.013 | 0.358 | 0.359 | 109.1 | 1.00× |
| lazy-ruby | 3 | 0.732 | 0.730 | 0.738 | 0.004 | 0.733 | 0.750 | 82.8 | 0.49× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
