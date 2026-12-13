# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.234 | 0.239 | 0.002 | 0.236 | 0.234 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.236 | 0.238 | 0.001 | 0.236 | 0.235 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.234 | 0.234 | 0.236 | 0.001 | 0.235 | 0.233 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.372 | 2.368 | 2.374 | 0.003 | 2.371 | 2.506 | 48.4 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.438 | 0.434 | 0.441 | 0.003 | 0.437 | 0.436 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.437 | 0.436 | 0.438 | 0.001 | 0.437 | 0.436 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.441 | 0.434 | 0.449 | 0.007 | 0.441 | 0.439 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.583 | 2.568 | 2.588 | 0.010 | 2.580 | 2.718 | 49.1 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.267 | 0.265 | 0.268 | 0.001 | 0.267 | 0.266 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.267 | 0.266 | 0.268 | 0.001 | 0.267 | 0.266 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.267 | 0.265 | 0.269 | 0.002 | 0.267 | 0.266 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.411 | 2.394 | 2.412 | 0.010 | 2.406 | 2.547 | 156.8 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.424 | 0.422 | 0.424 | 0.001 | 0.423 | 0.423 | 102.3 | 1.00× |
| lazy-ruby | 5 | 0.424 | 0.420 | 0.426 | 0.002 | 0.423 | 0.422 | 102.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.422 | 0.422 | 0.422 | 0.000 | 0.422 | 0.421 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.555 | 2.551 | 2.580 | 0.016 | 2.562 | 2.692 | 62.2 | 0.17× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.228 | 0.236 | 0.003 | 0.230 | 0.230 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.233 | 0.230 | 0.235 | 0.002 | 0.233 | 0.231 | 79.8 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.230 | 0.229 | 0.230 | 0.001 | 0.230 | 0.228 | 80.2 | 1.00× |
| lazy-ruby | 3 | 5.344 | 5.236 | 5.366 | 0.070 | 5.315 | 5.393 | 51.3 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.393 | 0.393 | 0.422 | 0.013 | 0.399 | 0.392 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.393 | 0.389 | 0.396 | 0.004 | 0.392 | 0.392 | 79.8 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.393 | 0.391 | 0.396 | 0.003 | 0.393 | 0.392 | 79.5 | 1.00× |
| lazy-ruby | 3 | 5.616 | 5.510 | 5.678 | 0.085 | 5.601 | 5.665 | 51.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.266 | 0.002 | 0.263 | 0.262 | 188.9 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.257 | 0.264 | 0.003 | 0.260 | 0.258 | 188.5 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.259 | 0.266 | 0.003 | 0.262 | 0.261 | 188.9 | 1.00× |
| lazy-ruby | 3 | 5.453 | 5.453 | 5.469 | 0.009 | 5.458 | 5.515 | 157.9 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.394 | 0.391 | 0.399 | 0.003 | 0.394 | 0.392 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.397 | 0.391 | 0.399 | 0.004 | 0.395 | 0.395 | 112.1 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.393 | 0.391 | 0.395 | 0.002 | 0.393 | 0.393 | 112.0 | 1.00× |
| lazy-ruby | 3 | 5.539 | 5.375 | 5.632 | 0.130 | 5.516 | 5.587 | 65.5 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.242 | 0.238 | 0.251 | 0.005 | 0.244 | 0.242 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.245 | 0.243 | 0.262 | 0.008 | 0.247 | 0.243 | 72.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.245 | 0.244 | 0.246 | 0.001 | 0.245 | 0.243 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.269 | 2.265 | 2.274 | 0.005 | 2.269 | 2.378 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.459 | 0.457 | 0.461 | 0.002 | 0.459 | 0.458 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.458 | 0.456 | 0.462 | 0.002 | 0.458 | 0.456 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.453 | 0.449 | 0.457 | 0.004 | 0.453 | 0.451 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.482 | 2.481 | 2.487 | 0.003 | 2.483 | 2.592 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.272 | 0.272 | 0.272 | 0.000 | 0.272 | 0.271 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.272 | 0.271 | 0.274 | 0.001 | 0.272 | 0.271 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.272 | 0.271 | 0.274 | 0.002 | 0.272 | 0.270 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.287 | 2.285 | 2.287 | 0.001 | 2.286 | 2.397 | 156.0 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.439 | 0.436 | 0.449 | 0.005 | 0.441 | 0.438 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.439 | 0.437 | 0.445 | 0.004 | 0.441 | 0.437 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.443 | 0.443 | 0.443 | 0.000 | 0.443 | 0.442 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.469 | 2.466 | 2.470 | 0.002 | 2.468 | 2.578 | 62.6 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.304 | 0.302 | 0.308 | 0.002 | 0.305 | 0.303 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.305 | 0.303 | 0.308 | 0.002 | 0.305 | 0.303 | 74.9 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.307 | 0.306 | 0.308 | 0.001 | 0.307 | 0.307 | 75.0 | 1.00× |
| lazy-ruby | 3 | 7.845 | 7.806 | 7.851 | 0.024 | 7.834 | 7.832 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.454 | 0.452 | 0.457 | 0.002 | 0.454 | 0.453 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.456 | 0.453 | 0.457 | 0.002 | 0.455 | 0.455 | 75.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.456 | 0.455 | 0.485 | 0.017 | 0.465 | 0.454 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.989 | 7.984 | 8.006 | 0.012 | 7.993 | 7.975 | 49.6 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.336 | 0.334 | 0.337 | 0.001 | 0.336 | 0.335 | 185.9 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.332 | 0.336 | 0.001 | 0.334 | 0.333 | 185.8 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.333 | 0.332 | 0.336 | 0.002 | 0.334 | 0.332 | 185.4 | 1.00× |
| lazy-ruby | 3 | 7.838 | 7.828 | 7.865 | 0.019 | 7.844 | 7.827 | 155.6 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.561 | 0.559 | 0.562 | 0.001 | 0.561 | 0.560 | 105.2 | 1.00× |
| lazy-ruby | 5 | 0.562 | 0.556 | 0.566 | 0.004 | 0.562 | 0.561 | 105.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.563 | 0.563 | 0.564 | 0.001 | 0.563 | 0.562 | 105.5 | 1.00× |
| lazy-ruby | 3 | 8.093 | 8.015 | 8.119 | 0.054 | 8.076 | 8.080 | 62.9 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.187 | 0.177 | 0.188 | 0.005 | 0.185 | 0.167 | 62.8 | 1.00× |
| lazy-ruby | 5 | 0.187 | 0.171 | 0.188 | 0.007 | 0.184 | 0.167 | 62.6 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.187 | 0.185 | 0.188 | 0.001 | 0.187 | 0.168 | 63.5 | 1.00× |
| lazy-ruby | 3 | 0.803 | 0.802 | 0.807 | 0.003 | 0.804 | 0.864 | 56.8 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.373 | 0.366 | 0.389 | 0.008 | 0.375 | 0.355 | 62.4 | 1.00× |
| lazy-ruby | 5 | 0.373 | 0.359 | 0.386 | 0.010 | 0.372 | 0.356 | 63.5 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.375 | 0.368 | 0.377 | 0.005 | 0.373 | 0.356 | 62.8 | 1.00× |
| lazy-ruby | 3 | 0.997 | 0.991 | 0.998 | 0.004 | 0.995 | 1.050 | 52.0 | 0.38× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.199 | 0.198 | 0.201 | 0.001 | 0.199 | 0.179 | 165.0 | 1.00× |
| lazy-ruby | 5 | 0.199 | 0.198 | 0.207 | 0.004 | 0.200 | 0.178 | 164.0 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.201 | 0.196 | 0.202 | 0.003 | 0.200 | 0.182 | 174.3 | 1.00× |
| lazy-ruby | 3 | 0.833 | 0.812 | 0.863 | 0.026 | 0.836 | 0.899 | 153.0 | 0.24× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.389 | 0.353 | 0.396 | 0.020 | 0.378 | 0.372 | 91.0 | 1.00× |
| lazy-ruby | 5 | 0.387 | 0.349 | 0.436 | 0.032 | 0.389 | 0.373 | 91.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.399 | 0.384 | 0.403 | 0.010 | 0.396 | 0.379 | 90.1 | 1.00× |
| lazy-ruby | 3 | 1.073 | 1.066 | 1.098 | 0.017 | 1.079 | 1.144 | 63.1 | 0.37× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.352 | 0.336 | 0.369 | 0.013 | 0.354 | 0.344 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.351 | 0.336 | 0.368 | 0.012 | 0.350 | 0.339 | 57.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.343 | 0.340 | 0.345 | 0.003 | 0.343 | 0.334 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.311 | 3.284 | 3.396 | 0.059 | 3.330 | 3.404 | 42.9 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.716 | 0.675 | 0.726 | 0.020 | 0.707 | 0.704 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.699 | 0.690 | 0.743 | 0.021 | 0.706 | 0.692 | 57.1 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.694 | 0.693 | 0.694 | 0.001 | 0.694 | 0.685 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.494 | 3.431 | 3.538 | 0.054 | 3.488 | 3.598 | 42.8 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.399 | 0.395 | 0.451 | 0.024 | 0.412 | 0.390 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.403 | 0.393 | 0.431 | 0.015 | 0.408 | 0.391 | 141.6 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.403 | 0.392 | 0.422 | 0.015 | 0.406 | 0.390 | 141.8 | 1.00× |
| lazy-ruby | 3 | 3.135 | 3.126 | 3.225 | 0.055 | 3.162 | 3.247 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.635 | 0.629 | 0.693 | 0.027 | 0.646 | 0.627 | 82.8 | 1.00× |
| lazy-ruby | 5 | 0.643 | 0.630 | 0.670 | 0.019 | 0.648 | 0.628 | 82.9 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.648 | 0.640 | 0.819 | 0.101 | 0.702 | 0.636 | 82.8 | 1.00× |
| lazy-ruby | 3 | 3.482 | 3.437 | 3.491 | 0.029 | 3.470 | 3.574 | 46.8 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.103

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.160 | 0.158 | 0.165 | 0.003 | 0.161 | 0.156 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.159 | 0.158 | 0.167 | 0.004 | 0.161 | 0.156 | 68.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.164 | 0.162 | 0.167 | 0.002 | 0.164 | 0.156 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.552 | 0.551 | 0.565 | 0.008 | 0.556 | 0.578 | 58.7 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.266 | 0.002 | 0.263 | 0.266 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.269 | 0.263 | 0.275 | 0.004 | 0.269 | 0.266 | 68.2 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.276 | 0.266 | 0.277 | 0.006 | 0.273 | 0.266 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.670 | 0.661 | 0.683 | 0.011 | 0.671 | 0.688 | 58.8 | 0.41× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.207 | 0.204 | 0.208 | 0.002 | 0.207 | 0.203 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.207 | 0.206 | 0.209 | 0.001 | 0.207 | 0.203 | 109.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.209 | 0.207 | 0.218 | 0.006 | 0.211 | 0.219 | 109.4 | 1.00× |
| lazy-ruby | 3 | 0.610 | 0.602 | 0.612 | 0.005 | 0.608 | 0.625 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.345 | 0.352 | 0.003 | 0.349 | 0.344 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.346 | 0.340 | 0.352 | 0.004 | 0.346 | 0.344 | 108.9 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.344 | 0.341 | 0.349 | 0.004 | 0.345 | 0.328 | 109.1 | 1.00× |
| lazy-ruby | 3 | 0.692 | 0.691 | 0.721 | 0.017 | 0.701 | 0.703 | 82.8 | 0.50× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
