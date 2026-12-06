# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.226 | 0.232 | 0.002 | 0.229 | 0.228 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.228 | 0.228 | 0.000 | 0.228 | 0.227 | 70.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.228 | 0.226 | 0.228 | 0.001 | 0.227 | 0.227 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.368 | 2.368 | 2.397 | 0.017 | 2.378 | 2.503 | 48.5 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.430 | 0.430 | 0.437 | 0.003 | 0.432 | 0.429 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.430 | 0.434 | 0.002 | 0.432 | 0.430 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.430 | 0.430 | 0.434 | 0.002 | 0.432 | 0.430 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.561 | 2.554 | 2.566 | 0.006 | 2.560 | 2.696 | 49.2 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.255 | 0.253 | 0.257 | 0.002 | 0.255 | 0.254 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.255 | 0.253 | 0.257 | 0.002 | 0.255 | 0.254 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.255 | 0.257 | 0.001 | 0.256 | 0.254 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.372 | 2.370 | 2.383 | 0.007 | 2.375 | 2.509 | 156.8 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.411 | 0.409 | 0.415 | 0.002 | 0.412 | 0.410 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.411 | 0.409 | 0.413 | 0.002 | 0.411 | 0.411 | 102.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.412 | 0.411 | 0.413 | 0.001 | 0.412 | 0.411 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.545 | 2.543 | 2.553 | 0.006 | 2.547 | 2.679 | 62.1 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.204 | 0.194 | 0.222 | 0.010 | 0.206 | 0.203 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.207 | 0.190 | 0.253 | 0.024 | 0.216 | 0.205 | 79.8 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.202 | 0.200 | 0.202 | 0.001 | 0.201 | 0.200 | 79.8 | 1.00× |
| lazy-ruby | 3 | 4.593 | 4.560 | 4.607 | 0.024 | 4.587 | 4.633 | 51.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.298 | 0.291 | 0.302 | 0.004 | 0.297 | 0.297 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.296 | 0.291 | 0.304 | 0.005 | 0.297 | 0.295 | 79.9 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.296 | 0.295 | 0.302 | 0.004 | 0.297 | 0.295 | 79.8 | 1.00× |
| lazy-ruby | 3 | 4.653 | 4.633 | 4.708 | 0.039 | 4.665 | 4.691 | 51.6 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.220 | 0.216 | 0.223 | 0.003 | 0.220 | 0.219 | 188.7 | 1.00× |
| lazy-ruby | 5 | 0.218 | 0.215 | 0.222 | 0.003 | 0.218 | 0.216 | 188.6 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.217 | 0.216 | 0.219 | 0.001 | 0.217 | 0.216 | 188.8 | 1.00× |
| lazy-ruby | 3 | 4.533 | 4.445 | 4.593 | 0.074 | 4.524 | 4.572 | 157.7 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.331 | 0.327 | 0.341 | 0.005 | 0.332 | 0.329 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.329 | 0.327 | 0.356 | 0.013 | 0.333 | 0.327 | 112.0 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.325 | 0.325 | 0.329 | 0.003 | 0.326 | 0.324 | 111.9 | 1.00× |
| lazy-ruby | 3 | 4.666 | 4.663 | 4.844 | 0.104 | 4.724 | 4.734 | 64.8 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.242 | 0.240 | 0.243 | 0.001 | 0.242 | 0.240 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.242 | 0.240 | 0.242 | 0.001 | 0.241 | 0.240 | 72.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.243 | 0.239 | 0.244 | 0.003 | 0.242 | 0.242 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.272 | 2.265 | 2.331 | 0.036 | 2.289 | 2.376 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.448 | 0.442 | 0.461 | 0.007 | 0.449 | 0.447 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.449 | 0.447 | 0.453 | 0.002 | 0.449 | 0.448 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.451 | 0.448 | 0.451 | 0.001 | 0.450 | 0.450 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.470 | 2.469 | 2.475 | 0.003 | 2.472 | 2.581 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.267 | 0.263 | 0.270 | 0.003 | 0.267 | 0.266 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.266 | 0.263 | 0.266 | 0.001 | 0.265 | 0.265 | 182.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.265 | 0.263 | 0.265 | 0.001 | 0.264 | 0.264 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.280 | 2.277 | 2.288 | 0.006 | 2.282 | 2.391 | 156.3 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.433 | 0.432 | 0.437 | 0.002 | 0.434 | 0.433 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.432 | 0.437 | 0.002 | 0.434 | 0.432 | 101.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.432 | 0.437 | 0.002 | 0.434 | 0.431 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.460 | 2.459 | 2.463 | 0.002 | 2.461 | 2.570 | 62.7 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.253 | 0.251 | 0.271 | 0.008 | 0.256 | 0.252 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.251 | 0.251 | 0.255 | 0.002 | 0.252 | 0.250 | 75.0 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.252 | 0.252 | 0.256 | 0.003 | 0.253 | 0.251 | 75.1 | 1.00× |
| lazy-ruby | 3 | 5.801 | 5.698 | 5.813 | 0.063 | 5.771 | 5.802 | 49.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.422 | 0.416 | 0.424 | 0.004 | 0.421 | 0.421 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.420 | 0.420 | 0.470 | 0.022 | 0.430 | 0.419 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.421 | 0.418 | 0.424 | 0.003 | 0.421 | 0.421 | 75.3 | 1.00× |
| lazy-ruby | 3 | 6.015 | 5.887 | 6.167 | 0.140 | 6.023 | 6.017 | 49.8 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.284 | 0.280 | 0.288 | 0.003 | 0.284 | 0.283 | 185.8 | 1.00× |
| lazy-ruby | 5 | 0.288 | 0.287 | 0.291 | 0.002 | 0.288 | 0.287 | 185.6 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.284 | 0.280 | 0.289 | 0.004 | 0.285 | 0.283 | 185.6 | 1.00× |
| lazy-ruby | 3 | 5.879 | 5.804 | 6.005 | 0.101 | 5.896 | 5.930 | 155.8 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.451 | 0.443 | 0.453 | 0.004 | 0.450 | 0.451 | 105.5 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.450 | 0.471 | 0.009 | 0.457 | 0.452 | 105.4 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.446 | 0.445 | 0.446 | 0.001 | 0.446 | 0.444 | 105.3 | 1.00× |
| lazy-ruby | 3 | 6.024 | 5.881 | 6.068 | 0.098 | 5.991 | 6.026 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.224 | 0.190 | 0.243 | 0.019 | 0.221 | 0.206 | 62.1 | 1.00× |
| lazy-ruby | 5 | 0.214 | 0.201 | 0.224 | 0.009 | 0.212 | 0.199 | 62.3 | 1.05× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.206 | 0.205 | 0.220 | 0.008 | 0.211 | 0.192 | 62.4 | 1.00× |
| lazy-ruby | 3 | 0.913 | 0.893 | 0.918 | 0.013 | 0.908 | 0.974 | 57.6 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.470 | 0.434 | 0.488 | 0.022 | 0.463 | 0.453 | 63.0 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.436 | 0.476 | 0.014 | 0.455 | 0.448 | 62.1 | 1.03× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.414 | 0.432 | 0.009 | 0.422 | 0.415 | 61.0 | 1.00× |
| lazy-ruby | 3 | 1.140 | 1.077 | 1.145 | 0.038 | 1.121 | 1.203 | 51.8 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.218 | 0.209 | 0.255 | 0.018 | 0.226 | 0.202 | 164.6 | 1.00× |
| lazy-ruby | 5 | 0.229 | 0.207 | 0.253 | 0.018 | 0.232 | 0.206 | 162.6 | 0.95× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.232 | 0.205 | 0.235 | 0.016 | 0.224 | 0.211 | 165.2 | 1.00× |
| lazy-ruby | 3 | 1.000 | 0.942 | 1.027 | 0.043 | 0.989 | 1.044 | 146.6 | 0.23× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.405 | 0.377 | 0.470 | 0.040 | 0.415 | 0.394 | 91.8 | 1.00× |
| lazy-ruby | 5 | 0.460 | 0.389 | 0.480 | 0.040 | 0.440 | 0.428 | 90.8 | 0.88× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.395 | 0.453 | 0.032 | 0.432 | 0.424 | 91.2 | 1.00× |
| lazy-ruby | 3 | 1.173 | 1.141 | 1.458 | 0.174 | 1.257 | 1.240 | 66.0 | 0.38× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.321 | 0.316 | 0.336 | 0.008 | 0.324 | 0.312 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.323 | 0.311 | 0.333 | 0.008 | 0.322 | 0.310 | 57.2 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.323 | 0.313 | 0.325 | 0.006 | 0.320 | 0.309 | 57.3 | 1.00× |
| lazy-ruby | 3 | 2.980 | 2.927 | 3.037 | 0.055 | 2.981 | 3.080 | 43.0 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.654 | 0.641 | 0.687 | 0.018 | 0.658 | 0.648 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.669 | 0.638 | 0.788 | 0.060 | 0.684 | 0.663 | 57.2 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.647 | 0.646 | 0.650 | 0.002 | 0.648 | 0.639 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.264 | 3.255 | 3.344 | 0.049 | 3.288 | 3.373 | 42.7 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.373 | 0.364 | 0.383 | 0.007 | 0.373 | 0.361 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.374 | 0.361 | 0.390 | 0.011 | 0.377 | 0.364 | 142.0 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.374 | 0.364 | 0.673 | 0.175 | 0.471 | 0.358 | 141.9 | 1.00× |
| lazy-ruby | 3 | 2.924 | 2.888 | 2.985 | 0.049 | 2.932 | 3.022 | 127.0 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.594 | 0.589 | 0.723 | 0.058 | 0.620 | 0.579 | 82.9 | 1.00× |
| lazy-ruby | 5 | 0.596 | 0.587 | 0.620 | 0.013 | 0.600 | 0.583 | 82.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.610 | 0.603 | 0.650 | 0.025 | 0.621 | 0.596 | 83.0 | 1.00× |
| lazy-ruby | 3 | 3.227 | 3.160 | 3.264 | 0.053 | 3.217 | 3.318 | 46.7 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.91

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.235 | 0.234 | 0.237 | 0.001 | 0.235 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.236 | 0.244 | 0.004 | 0.239 | 0.250 | 68.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.239 | 0.238 | 0.251 | 0.007 | 0.243 | 0.250 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.804 | 0.802 | 0.809 | 0.004 | 0.805 | 0.828 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.464 | 0.454 | 0.466 | 0.006 | 0.461 | 0.469 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.452 | 0.460 | 0.003 | 0.456 | 0.453 | 68.1 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.459 | 0.457 | 0.460 | 0.001 | 0.459 | 0.453 | 68.4 | 1.00× |
| lazy-ruby | 3 | 1.024 | 1.022 | 1.040 | 0.010 | 1.029 | 1.047 | 58.8 | 0.45× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.285 | 0.283 | 0.285 | 0.001 | 0.284 | 0.281 | 109.4 | 1.00× |
| lazy-ruby | 5 | 0.290 | 0.286 | 0.297 | 0.005 | 0.290 | 0.297 | 109.3 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.285 | 0.283 | 0.286 | 0.002 | 0.285 | 0.281 | 109.4 | 1.00× |
| lazy-ruby | 3 | 0.857 | 0.846 | 0.862 | 0.008 | 0.855 | 0.859 | 100.6 | 0.33× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.501 | 0.496 | 0.504 | 0.003 | 0.500 | 0.500 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.498 | 0.498 | 0.501 | 0.001 | 0.499 | 0.500 | 108.7 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.504 | 0.503 | 0.514 | 0.006 | 0.507 | 0.500 | 109.2 | 1.00× |
| lazy-ruby | 3 | 1.065 | 1.059 | 1.081 | 0.011 | 1.068 | 1.094 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
