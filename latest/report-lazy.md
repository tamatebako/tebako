# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.236 | 0.238 | 0.001 | 0.238 | 0.237 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.234 | 0.239 | 0.002 | 0.238 | 0.237 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.237 | 0.236 | 0.238 | 0.001 | 0.237 | 0.236 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.381 | 2.380 | 2.386 | 0.003 | 2.382 | 2.516 | 49.4 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.439 | 0.437 | 0.443 | 0.002 | 0.440 | 0.439 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.439 | 0.436 | 0.443 | 0.003 | 0.439 | 0.438 | 70.5 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.439 | 0.435 | 0.445 | 0.005 | 0.440 | 0.437 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.582 | 2.572 | 2.604 | 0.017 | 2.586 | 2.719 | 49.3 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.264 | 0.259 | 0.264 | 0.003 | 0.262 | 0.262 | 180.1 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.258 | 0.266 | 0.003 | 0.261 | 0.260 | 180.3 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.257 | 0.259 | 0.001 | 0.259 | 0.258 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.390 | 2.383 | 2.412 | 0.015 | 2.395 | 2.526 | 156.1 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.422 | 0.420 | 0.424 | 0.001 | 0.422 | 0.422 | 102.3 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.417 | 0.427 | 0.005 | 0.421 | 0.418 | 102.1 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.416 | 0.420 | 0.002 | 0.419 | 0.418 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.591 | 2.584 | 2.593 | 0.005 | 2.590 | 2.727 | 61.9 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.173 | 0.171 | 0.177 | 0.003 | 0.174 | 0.172 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.172 | 0.170 | 0.180 | 0.004 | 0.174 | 0.172 | 79.6 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.172 | 0.171 | 0.172 | 0.001 | 0.172 | 0.170 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.437 | 4.433 | 4.474 | 0.023 | 4.448 | 4.461 | 51.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.325 | 0.323 | 0.331 | 0.003 | 0.326 | 0.324 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.326 | 0.321 | 0.330 | 0.003 | 0.326 | 0.324 | 79.9 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.323 | 0.321 | 0.323 | 0.001 | 0.322 | 0.322 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.590 | 4.581 | 4.592 | 0.006 | 4.588 | 4.614 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.203 | 0.201 | 0.207 | 0.002 | 0.203 | 0.202 | 188.8 | 1.00× |
| lazy-ruby | 5 | 0.203 | 0.201 | 0.207 | 0.002 | 0.204 | 0.203 | 188.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.204 | 0.202 | 0.204 | 0.001 | 0.204 | 0.203 | 189.0 | 1.00× |
| lazy-ruby | 3 | 4.459 | 4.441 | 4.468 | 0.013 | 4.456 | 4.484 | 157.9 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.301 | 0.299 | 0.303 | 0.002 | 0.301 | 0.301 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.305 | 0.301 | 0.306 | 0.002 | 0.304 | 0.302 | 112.2 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.301 | 0.300 | 0.306 | 0.003 | 0.302 | 0.300 | 112.4 | 1.00× |
| lazy-ruby | 3 | 4.561 | 4.550 | 4.566 | 0.008 | 4.559 | 4.585 | 65.0 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.238 | 0.240 | 0.001 | 0.239 | 0.237 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.234 | 0.240 | 0.002 | 0.238 | 0.237 | 72.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.238 | 0.238 | 0.240 | 0.001 | 0.239 | 0.238 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.247 | 2.242 | 2.264 | 0.011 | 2.251 | 2.357 | 47.3 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.446 | 0.447 | 0.001 | 0.447 | 0.445 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.447 | 0.443 | 0.451 | 0.003 | 0.447 | 0.446 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.447 | 0.453 | 0.004 | 0.449 | 0.446 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.449 | 2.447 | 2.467 | 0.011 | 2.455 | 2.560 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.262 | 0.268 | 0.002 | 0.264 | 0.263 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.265 | 0.263 | 0.268 | 0.002 | 0.265 | 0.264 | 182.5 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.264 | 0.263 | 0.266 | 0.001 | 0.264 | 0.263 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.271 | 2.269 | 2.275 | 0.003 | 2.271 | 2.384 | 156.1 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.427 | 0.426 | 0.432 | 0.003 | 0.428 | 0.426 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.428 | 0.426 | 0.447 | 0.009 | 0.431 | 0.427 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.426 | 0.426 | 0.428 | 0.001 | 0.427 | 0.425 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.428 | 2.426 | 2.428 | 0.001 | 2.427 | 2.539 | 62.6 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.305 | 0.303 | 0.305 | 0.001 | 0.305 | 0.304 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.305 | 0.303 | 0.307 | 0.001 | 0.305 | 0.304 | 75.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.305 | 0.305 | 0.310 | 0.003 | 0.307 | 0.305 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.823 | 7.811 | 7.825 | 0.007 | 7.820 | 7.810 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.454 | 0.453 | 0.456 | 0.001 | 0.454 | 0.452 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.452 | 0.460 | 0.003 | 0.455 | 0.453 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.454 | 0.453 | 0.455 | 0.001 | 0.454 | 0.452 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.983 | 7.976 | 7.985 | 0.005 | 7.981 | 7.971 | 49.6 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.331 | 0.329 | 0.333 | 0.001 | 0.332 | 0.331 | 185.9 | 1.00× |
| lazy-ruby | 5 | 0.332 | 0.332 | 0.336 | 0.002 | 0.333 | 0.330 | 185.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.331 | 0.330 | 0.332 | 0.001 | 0.331 | 0.330 | 185.9 | 1.00× |
| lazy-ruby | 3 | 7.851 | 7.838 | 7.865 | 0.014 | 7.851 | 7.840 | 155.3 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.558 | 0.557 | 0.561 | 0.001 | 0.559 | 0.558 | 105.3 | 1.00× |
| lazy-ruby | 5 | 0.558 | 0.555 | 0.565 | 0.004 | 0.559 | 0.557 | 105.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.563 | 0.562 | 0.565 | 0.002 | 0.563 | 0.562 | 105.0 | 1.00× |
| lazy-ruby | 3 | 8.062 | 8.055 | 8.085 | 0.015 | 8.068 | 8.048 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.197 | 0.196 | 0.201 | 0.002 | 0.198 | 0.178 | 63.3 | 1.00× |
| lazy-ruby | 5 | 0.197 | 0.182 | 0.201 | 0.007 | 0.194 | 0.178 | 62.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.197 | 0.195 | 0.202 | 0.004 | 0.198 | 0.179 | 63.0 | 1.00× |
| lazy-ruby | 3 | 0.867 | 0.851 | 0.884 | 0.017 | 0.867 | 0.919 | 53.2 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.396 | 0.383 | 0.418 | 0.014 | 0.397 | 0.376 | 62.2 | 1.00× |
| lazy-ruby | 5 | 0.393 | 0.390 | 0.398 | 0.004 | 0.394 | 0.376 | 61.2 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.392 | 0.391 | 0.397 | 0.003 | 0.394 | 0.377 | 61.6 | 1.00× |
| lazy-ruby | 3 | 1.057 | 1.052 | 1.079 | 0.014 | 1.062 | 1.108 | 54.0 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.209 | 0.199 | 0.213 | 0.005 | 0.208 | 0.190 | 163.7 | 1.00× |
| lazy-ruby | 5 | 0.206 | 0.196 | 0.208 | 0.006 | 0.203 | 0.189 | 163.8 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.208 | 0.201 | 0.210 | 0.005 | 0.206 | 0.189 | 164.9 | 1.00× |
| lazy-ruby | 3 | 0.874 | 0.863 | 0.904 | 0.021 | 0.880 | 0.930 | 147.1 | 0.24× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.378 | 0.363 | 0.383 | 0.010 | 0.373 | 0.358 | 90.2 | 1.00× |
| lazy-ruby | 5 | 0.368 | 0.365 | 0.402 | 0.015 | 0.376 | 0.359 | 90.3 | 1.03× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.381 | 0.376 | 0.402 | 0.014 | 0.386 | 0.367 | 91.6 | 1.00× |
| lazy-ruby | 3 | 1.043 | 1.028 | 1.057 | 0.015 | 1.042 | 1.095 | 64.8 | 0.37× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.558 | 0.492 | 0.655 | 0.065 | 0.570 | 0.541 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.544 | 0.503 | 0.573 | 0.025 | 0.541 | 0.535 | 57.3 | 1.03× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.532 | 0.498 | 0.559 | 0.030 | 0.529 | 0.524 | 57.4 | 1.00× |
| lazy-ruby | 3 | 4.721 | 4.629 | 4.764 | 0.069 | 4.705 | 4.848 | 43.0 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.013 | 0.992 | 1.046 | 0.024 | 1.016 | 0.997 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.991 | 0.936 | 1.046 | 0.046 | 0.993 | 0.982 | 57.2 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.118 | 0.991 | 1.151 | 0.084 | 1.086 | 1.111 | 57.4 | 1.00× |
| lazy-ruby | 3 | 6.425 | 5.214 | 6.625 | 0.763 | 6.088 | 6.558 | 42.8 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.618 | 0.551 | 0.833 | 0.109 | 0.648 | 0.607 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.607 | 0.588 | 0.784 | 0.082 | 0.641 | 0.590 | 142.0 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.584 | 0.562 | 0.757 | 0.107 | 0.634 | 0.572 | 142.3 | 1.00× |
| lazy-ruby | 3 | 4.706 | 4.507 | 4.840 | 0.168 | 4.685 | 4.878 | 126.9 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.008 | 0.939 | 1.055 | 0.049 | 1.008 | 0.997 | 83.0 | 1.00× |
| lazy-ruby | 5 | 0.969 | 0.944 | 1.063 | 0.046 | 0.986 | 0.952 | 82.8 | 1.04× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.955 | 0.921 | 1.046 | 0.064 | 0.974 | 0.944 | 83.0 | 1.00× |
| lazy-ruby | 3 | 5.195 | 4.964 | 5.235 | 0.146 | 5.131 | 5.354 | 46.7 | 0.18× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.105

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.267 | 0.258 | 0.273 | 0.006 | 0.266 | 0.281 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.265 | 0.256 | 0.268 | 0.005 | 0.262 | 0.266 | 68.3 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.266 | 0.250 | 0.267 | 0.009 | 0.261 | 0.266 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.884 | 0.878 | 0.896 | 0.009 | 0.886 | 0.906 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.479 | 0.476 | 0.482 | 0.003 | 0.479 | 0.469 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.500 | 0.496 | 0.515 | 0.007 | 0.502 | 0.500 | 68.3 | 0.96× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.485 | 0.484 | 0.504 | 0.011 | 0.491 | 0.484 | 68.4 | 1.00× |
| lazy-ruby | 3 | 1.121 | 1.115 | 1.139 | 0.013 | 1.125 | 1.141 | 58.8 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.315 | 0.304 | 0.351 | 0.020 | 0.321 | 0.312 | 109.4 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.308 | 0.340 | 0.014 | 0.327 | 0.328 | 108.8 | 0.94× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.332 | 0.311 | 0.335 | 0.013 | 0.326 | 0.328 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.942 | 0.939 | 0.953 | 0.008 | 0.945 | 0.984 | 100.7 | 0.35× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.565 | 0.541 | 0.581 | 0.017 | 0.562 | 0.562 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.566 | 0.555 | 0.570 | 0.007 | 0.564 | 0.562 | 108.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.570 | 0.560 | 0.579 | 0.010 | 0.570 | 0.562 | 108.9 | 1.00× |
| lazy-ruby | 3 | 1.166 | 1.133 | 1.189 | 0.028 | 1.163 | 1.188 | 82.9 | 0.49× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
