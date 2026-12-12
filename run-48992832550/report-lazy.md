# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.237 | 0.235 | 0.241 | 0.002 | 0.237 | 0.235 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.239 | 0.237 | 0.243 | 0.002 | 0.240 | 0.239 | 70.5 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.238 | 0.234 | 0.244 | 0.005 | 0.239 | 0.236 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.398 | 2.396 | 2.410 | 0.007 | 2.402 | 2.534 | 48.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.441 | 0.439 | 0.447 | 0.003 | 0.441 | 0.439 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.441 | 0.449 | 0.003 | 0.445 | 0.444 | 70.6 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.443 | 0.441 | 0.451 | 0.005 | 0.445 | 0.442 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.603 | 2.599 | 2.629 | 0.016 | 2.610 | 2.737 | 49.3 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.268 | 0.266 | 0.291 | 0.011 | 0.272 | 0.266 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.267 | 0.266 | 0.299 | 0.014 | 0.274 | 0.267 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.267 | 0.261 | 0.268 | 0.004 | 0.265 | 0.267 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.419 | 2.415 | 2.479 | 0.036 | 2.438 | 2.558 | 156.9 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.449 | 0.430 | 0.583 | 0.065 | 0.479 | 0.447 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.430 | 0.426 | 0.510 | 0.042 | 0.459 | 0.428 | 102.0 | 1.04× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.431 | 0.431 | 0.433 | 0.001 | 0.432 | 0.430 | 102.4 | 1.00× |
| lazy-ruby | 3 | 2.598 | 2.572 | 2.609 | 0.019 | 2.593 | 2.735 | 62.0 | 0.17× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.186 | 0.186 | 0.188 | 0.001 | 0.186 | 0.186 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.186 | 0.184 | 0.188 | 0.002 | 0.186 | 0.184 | 79.9 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.184 | 0.184 | 0.186 | 0.001 | 0.184 | 0.183 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.386 | 4.298 | 4.523 | 0.113 | 4.403 | 4.403 | 51.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.332 | 0.329 | 0.336 | 0.003 | 0.331 | 0.330 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.331 | 0.328 | 0.347 | 0.008 | 0.334 | 0.329 | 79.7 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.332 | 0.332 | 0.333 | 0.001 | 0.332 | 0.330 | 79.9 | 1.00× |
| lazy-ruby | 3 | 4.452 | 4.445 | 4.480 | 0.019 | 4.459 | 4.471 | 51.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.217 | 0.211 | 0.221 | 0.004 | 0.217 | 0.216 | 188.5 | 1.00× |
| lazy-ruby | 5 | 0.217 | 0.214 | 0.221 | 0.003 | 0.218 | 0.216 | 188.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.219 | 0.219 | 0.219 | 0.000 | 0.219 | 0.218 | 189.1 | 1.00× |
| lazy-ruby | 3 | 4.395 | 4.380 | 4.442 | 0.033 | 4.406 | 4.415 | 157.7 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.316 | 0.313 | 0.321 | 0.003 | 0.317 | 0.315 | 111.9 | 1.00× |
| lazy-ruby | 5 | 0.317 | 0.313 | 0.322 | 0.003 | 0.318 | 0.315 | 112.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.319 | 0.319 | 0.321 | 0.001 | 0.320 | 0.318 | 112.2 | 1.00× |
| lazy-ruby | 3 | 4.446 | 4.430 | 4.467 | 0.018 | 4.448 | 4.468 | 65.0 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.243 | 0.234 | 0.243 | 0.004 | 0.241 | 0.241 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.242 | 0.241 | 0.245 | 0.001 | 0.243 | 0.241 | 72.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.243 | 0.242 | 0.255 | 0.007 | 0.247 | 0.241 | 72.1 | 1.00× |
| lazy-ruby | 3 | 2.247 | 2.245 | 2.261 | 0.008 | 2.251 | 2.358 | 47.3 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.451 | 0.451 | 0.453 | 0.001 | 0.452 | 0.451 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.453 | 0.449 | 0.468 | 0.008 | 0.455 | 0.451 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.451 | 0.451 | 0.464 | 0.007 | 0.455 | 0.450 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.469 | 2.466 | 2.475 | 0.005 | 2.470 | 2.580 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.263 | 0.267 | 0.002 | 0.264 | 0.263 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.265 | 0.263 | 0.265 | 0.001 | 0.264 | 0.263 | 182.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.264 | 0.263 | 0.265 | 0.001 | 0.264 | 0.263 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.276 | 2.271 | 2.281 | 0.005 | 2.276 | 2.387 | 156.2 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.435 | 0.434 | 0.441 | 0.003 | 0.437 | 0.435 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.437 | 0.435 | 0.440 | 0.002 | 0.437 | 0.435 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.428 | 0.432 | 0.002 | 0.431 | 0.430 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.441 | 2.437 | 2.445 | 0.004 | 2.441 | 2.552 | 62.7 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.304 | 0.310 | 0.003 | 0.306 | 0.304 | 74.9 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.304 | 0.307 | 0.001 | 0.306 | 0.305 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.305 | 0.305 | 0.307 | 0.001 | 0.306 | 0.305 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.808 | 7.805 | 7.808 | 0.002 | 7.807 | 7.794 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.453 | 0.451 | 0.456 | 0.002 | 0.453 | 0.452 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.453 | 0.450 | 0.455 | 0.002 | 0.453 | 0.452 | 75.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.452 | 0.451 | 0.453 | 0.001 | 0.452 | 0.451 | 75.4 | 1.00× |
| lazy-ruby | 3 | 7.925 | 7.917 | 7.966 | 0.027 | 7.936 | 7.915 | 49.7 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.334 | 0.332 | 0.334 | 0.001 | 0.333 | 0.333 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.335 | 0.334 | 0.337 | 0.002 | 0.336 | 0.334 | 185.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.335 | 0.335 | 0.335 | 0.000 | 0.335 | 0.334 | 185.7 | 1.00× |
| lazy-ruby | 3 | 7.853 | 7.822 | 7.877 | 0.027 | 7.851 | 7.844 | 156.3 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.563 | 0.562 | 0.565 | 0.001 | 0.563 | 0.562 | 105.2 | 1.00× |
| lazy-ruby | 5 | 0.564 | 0.562 | 0.569 | 0.003 | 0.564 | 0.563 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.563 | 0.562 | 0.566 | 0.002 | 0.564 | 0.562 | 105.4 | 1.00× |
| lazy-ruby | 3 | 8.087 | 8.086 | 8.111 | 0.014 | 8.095 | 8.090 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.217 | 0.205 | 0.218 | 0.006 | 0.214 | 0.202 | 63.5 | 1.00× |
| lazy-ruby | 5 | 0.213 | 0.202 | 0.252 | 0.020 | 0.220 | 0.202 | 62.8 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.291 | 0.260 | 0.324 | 0.032 | 0.291 | 0.270 | 62.0 | 1.00× |
| lazy-ruby | 3 | 1.075 | 0.975 | 1.098 | 0.065 | 1.049 | 1.145 | 55.0 | 0.27× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.439 | 0.387 | 0.502 | 0.051 | 0.442 | 0.413 | 62.5 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.389 | 0.493 | 0.043 | 0.437 | 0.401 | 62.5 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.418 | 0.411 | 0.456 | 0.024 | 0.428 | 0.407 | 63.3 | 1.00× |
| lazy-ruby | 3 | 1.201 | 1.187 | 1.268 | 0.043 | 1.218 | 1.266 | 51.1 | 0.35× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.274 | 0.243 | 0.312 | 0.025 | 0.273 | 0.253 | 163.7 | 1.00× |
| lazy-ruby | 5 | 0.252 | 0.242 | 0.256 | 0.006 | 0.250 | 0.234 | 164.4 | 1.08× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.238 | 0.261 | 0.013 | 0.252 | 0.242 | 163.4 | 1.00× |
| lazy-ruby | 3 | 1.149 | 1.038 | 1.157 | 0.066 | 1.115 | 1.244 | 146.1 | 0.23× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.560 | 0.535 | 0.674 | 0.061 | 0.587 | 0.536 | 94.5 | 1.00× |
| lazy-ruby | 5 | 0.577 | 0.531 | 0.623 | 0.033 | 0.577 | 0.549 | 98.1 | 0.97× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.585 | 0.560 | 0.797 | 0.130 | 0.647 | 0.560 | 92.4 | 1.00× |
| lazy-ruby | 3 | 1.551 | 1.424 | 1.650 | 0.113 | 1.542 | 1.621 | 66.5 | 0.38× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.468 | 0.417 | 0.626 | 0.080 | 0.492 | 0.460 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.479 | 0.394 | 0.591 | 0.084 | 0.487 | 0.471 | 57.2 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.469 | 0.389 | 0.474 | 0.047 | 0.444 | 0.457 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.787 | 3.743 | 4.086 | 0.187 | 3.872 | 3.905 | 43.1 | 0.12× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.792 | 0.757 | 0.839 | 0.031 | 0.791 | 0.783 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.821 | 0.748 | 0.956 | 0.082 | 0.825 | 0.806 | 57.3 | 0.96× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.732 | 0.705 | 0.839 | 0.071 | 0.759 | 0.717 | 57.4 | 1.00× |
| lazy-ruby | 3 | 3.611 | 3.582 | 4.289 | 0.400 | 3.827 | 3.713 | 42.8 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.490 | 0.451 | 0.563 | 0.044 | 0.500 | 0.476 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.483 | 0.440 | 0.527 | 0.037 | 0.477 | 0.477 | 141.8 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.573 | 0.513 | 0.605 | 0.046 | 0.564 | 0.561 | 141.9 | 1.00× |
| lazy-ruby | 3 | 4.234 | 3.941 | 4.278 | 0.183 | 4.151 | 4.091 | 128.8 | 0.14× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.759 | 0.720 | 0.878 | 0.069 | 0.785 | 0.750 | 83.1 | 1.00× |
| lazy-ruby | 5 | 0.802 | 0.722 | 0.926 | 0.083 | 0.802 | 0.792 | 82.9 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.775 | 0.768 | 0.791 | 0.012 | 0.778 | 0.765 | 83.4 | 1.00× |
| lazy-ruby | 3 | 4.050 | 4.034 | 4.120 | 0.046 | 4.068 | 4.177 | 47.1 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.100

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.236 | 0.240 | 0.002 | 0.238 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.241 | 0.237 | 0.245 | 0.003 | 0.241 | 0.234 | 68.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.239 | 0.239 | 0.239 | 0.000 | 0.239 | 0.250 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.816 | 0.809 | 0.823 | 0.007 | 0.816 | 0.844 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.462 | 0.461 | 0.483 | 0.009 | 0.466 | 0.484 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.458 | 0.457 | 0.475 | 0.008 | 0.462 | 0.453 | 68.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.461 | 0.460 | 0.463 | 0.002 | 0.461 | 0.453 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.039 | 1.016 | 1.045 | 0.016 | 1.034 | 1.078 | 58.8 | 0.44× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.287 | 0.286 | 0.289 | 0.001 | 0.287 | 0.281 | 109.4 | 1.00× |
| lazy-ruby | 5 | 0.287 | 0.287 | 0.295 | 0.004 | 0.290 | 0.281 | 109.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.294 | 0.289 | 0.295 | 0.003 | 0.293 | 0.297 | 109.7 | 1.00× |
| lazy-ruby | 3 | 0.865 | 0.861 | 0.868 | 0.004 | 0.865 | 0.891 | 100.4 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.512 | 0.506 | 0.516 | 0.004 | 0.511 | 0.500 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.516 | 0.507 | 0.537 | 0.011 | 0.518 | 0.516 | 109.0 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.517 | 0.509 | 0.517 | 0.004 | 0.514 | 0.500 | 109.2 | 1.00× |
| lazy-ruby | 3 | 1.078 | 1.072 | 1.080 | 0.004 | 1.077 | 1.094 | 82.9 | 0.48× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
