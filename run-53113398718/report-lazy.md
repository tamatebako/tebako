# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.234 | 0.236 | 0.001 | 0.234 | 0.233 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.234 | 0.234 | 0.236 | 0.001 | 0.235 | 0.233 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.235 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.365 | 2.356 | 2.370 | 0.007 | 2.364 | 2.499 | 49.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.436 | 0.434 | 0.439 | 0.002 | 0.437 | 0.436 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.436 | 0.435 | 0.445 | 0.004 | 0.438 | 0.435 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.436 | 0.436 | 0.438 | 0.001 | 0.437 | 0.436 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.576 | 2.569 | 2.577 | 0.004 | 2.574 | 2.711 | 48.5 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.265 | 0.264 | 0.280 | 0.007 | 0.268 | 0.265 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.265 | 0.263 | 0.276 | 0.005 | 0.267 | 0.265 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.266 | 0.265 | 0.267 | 0.001 | 0.266 | 0.264 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.403 | 2.390 | 2.409 | 0.010 | 2.401 | 2.540 | 157.6 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.418 | 0.417 | 0.422 | 0.002 | 0.419 | 0.417 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.417 | 0.421 | 0.002 | 0.419 | 0.417 | 102.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.419 | 0.417 | 0.420 | 0.001 | 0.419 | 0.417 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.564 | 2.561 | 2.565 | 0.002 | 2.563 | 2.699 | 62.1 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.233 | 0.237 | 0.002 | 0.235 | 0.233 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.233 | 0.233 | 0.236 | 0.002 | 0.234 | 0.233 | 79.8 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.233 | 0.236 | 0.002 | 0.234 | 0.233 | 79.5 | 1.00× |
| lazy-ruby | 3 | 5.746 | 5.697 | 5.779 | 0.042 | 5.741 | 5.782 | 51.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.426 | 0.424 | 0.440 | 0.006 | 0.429 | 0.425 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.429 | 0.422 | 0.431 | 0.004 | 0.427 | 0.428 | 79.8 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.424 | 0.424 | 0.427 | 0.002 | 0.425 | 0.423 | 79.8 | 1.00× |
| lazy-ruby | 3 | 5.908 | 5.884 | 5.930 | 0.023 | 5.907 | 5.940 | 51.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.270 | 0.268 | 0.272 | 0.002 | 0.270 | 0.268 | 188.6 | 1.00× |
| lazy-ruby | 5 | 0.270 | 0.268 | 0.272 | 0.002 | 0.271 | 0.270 | 188.5 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.270 | 0.268 | 0.270 | 0.001 | 0.270 | 0.269 | 188.5 | 1.00× |
| lazy-ruby | 3 | 5.745 | 5.699 | 5.819 | 0.061 | 5.754 | 5.813 | 157.9 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.404 | 0.401 | 0.409 | 0.003 | 0.405 | 0.403 | 111.9 | 1.00× |
| lazy-ruby | 5 | 0.403 | 0.401 | 0.407 | 0.003 | 0.403 | 0.401 | 112.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.404 | 0.401 | 0.407 | 0.003 | 0.404 | 0.402 | 112.2 | 1.00× |
| lazy-ruby | 3 | 5.888 | 5.869 | 5.930 | 0.031 | 5.896 | 5.919 | 64.8 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.237 | 0.236 | 0.239 | 0.002 | 0.238 | 0.237 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.240 | 0.237 | 0.243 | 0.003 | 0.240 | 0.239 | 72.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.240 | 0.239 | 0.240 | 0.000 | 0.240 | 0.239 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.277 | 2.260 | 2.326 | 0.035 | 2.288 | 2.376 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.449 | 0.447 | 0.451 | 0.002 | 0.449 | 0.448 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.450 | 0.446 | 0.453 | 0.003 | 0.449 | 0.448 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.450 | 0.449 | 0.453 | 0.002 | 0.451 | 0.450 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.475 | 2.468 | 2.478 | 0.005 | 2.474 | 2.586 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.260 | 0.260 | 0.264 | 0.002 | 0.261 | 0.260 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.260 | 0.260 | 0.261 | 0.000 | 0.260 | 0.259 | 182.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.262 | 0.260 | 0.264 | 0.002 | 0.262 | 0.260 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.300 | 2.288 | 2.303 | 0.008 | 2.297 | 2.414 | 156.0 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.435 | 0.433 | 0.436 | 0.001 | 0.434 | 0.433 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.432 | 0.436 | 0.001 | 0.435 | 0.433 | 101.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.437 | 0.436 | 0.438 | 0.001 | 0.437 | 0.435 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.480 | 2.473 | 2.497 | 0.012 | 2.483 | 2.586 | 62.7 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.320 | 0.317 | 0.323 | 0.002 | 0.320 | 0.318 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.322 | 0.318 | 0.326 | 0.003 | 0.321 | 0.319 | 75.0 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.320 | 0.318 | 0.322 | 0.002 | 0.320 | 0.319 | 73.1 | 1.00× |
| lazy-ruby | 3 | 7.459 | 7.454 | 7.506 | 0.029 | 7.473 | 7.472 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.549 | 0.540 | 0.553 | 0.005 | 0.549 | 0.549 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.546 | 0.544 | 0.548 | 0.002 | 0.546 | 0.544 | 75.0 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.548 | 0.544 | 0.551 | 0.003 | 0.548 | 0.547 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.695 | 7.663 | 7.728 | 0.032 | 7.696 | 7.717 | 49.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.356 | 0.353 | 0.365 | 0.005 | 0.357 | 0.354 | 186.0 | 1.00× |
| lazy-ruby | 5 | 0.351 | 0.349 | 0.360 | 0.004 | 0.353 | 0.351 | 185.5 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.353 | 0.351 | 0.355 | 0.002 | 0.353 | 0.351 | 185.4 | 1.00× |
| lazy-ruby | 3 | 7.516 | 7.512 | 7.541 | 0.016 | 7.523 | 7.518 | 155.6 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.573 | 0.565 | 0.578 | 0.005 | 0.572 | 0.571 | 105.2 | 1.00× |
| lazy-ruby | 5 | 0.569 | 0.565 | 0.573 | 0.003 | 0.569 | 0.568 | 105.2 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.569 | 0.561 | 0.575 | 0.007 | 0.568 | 0.568 | 105.3 | 1.00× |
| lazy-ruby | 3 | 7.733 | 7.688 | 7.736 | 0.027 | 7.719 | 7.729 | 63.1 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.195 | 0.192 | 0.199 | 0.003 | 0.195 | 0.174 | 61.2 | 1.00× |
| lazy-ruby | 5 | 0.193 | 0.178 | 0.196 | 0.008 | 0.189 | 0.174 | 63.1 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.203 | 0.199 | 0.206 | 0.004 | 0.202 | 0.191 | 63.2 | 1.00× |
| lazy-ruby | 3 | 0.882 | 0.838 | 0.892 | 0.029 | 0.871 | 0.943 | 54.3 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.385 | 0.377 | 0.403 | 0.011 | 0.386 | 0.370 | 62.6 | 1.00× |
| lazy-ruby | 5 | 0.388 | 0.371 | 0.402 | 0.012 | 0.385 | 0.369 | 63.7 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.393 | 0.389 | 0.395 | 0.003 | 0.392 | 0.370 | 62.1 | 1.00× |
| lazy-ruby | 3 | 1.069 | 1.028 | 1.080 | 0.028 | 1.059 | 1.128 | 52.9 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.202 | 0.197 | 0.213 | 0.007 | 0.203 | 0.185 | 164.4 | 1.00× |
| lazy-ruby | 5 | 0.206 | 0.200 | 0.209 | 0.003 | 0.205 | 0.185 | 163.3 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.210 | 0.197 | 0.213 | 0.008 | 0.207 | 0.188 | 164.0 | 1.00× |
| lazy-ruby | 3 | 0.901 | 0.881 | 0.910 | 0.015 | 0.897 | 0.956 | 149.7 | 0.23× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.372 | 0.359 | 0.381 | 0.008 | 0.371 | 0.355 | 92.3 | 1.00× |
| lazy-ruby | 5 | 0.376 | 0.361 | 0.400 | 0.014 | 0.378 | 0.354 | 98.4 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.372 | 0.358 | 0.375 | 0.009 | 0.368 | 0.355 | 91.5 | 1.00× |
| lazy-ruby | 3 | 1.029 | 1.015 | 1.045 | 0.015 | 1.029 | 1.071 | 64.6 | 0.36× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.420 | 0.529 | 0.045 | 0.451 | 0.420 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.462 | 0.371 | 0.485 | 0.047 | 0.439 | 0.449 | 57.3 | 0.94× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.396 | 0.394 | 0.407 | 0.007 | 0.399 | 0.386 | 57.3 | 1.00× |
| lazy-ruby | 3 | 3.537 | 3.524 | 3.778 | 0.143 | 3.613 | 3.668 | 42.9 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.739 | 0.718 | 0.792 | 0.028 | 0.747 | 0.731 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.732 | 0.699 | 0.756 | 0.021 | 0.732 | 0.724 | 57.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.737 | 0.730 | 0.753 | 0.012 | 0.740 | 0.723 | 57.2 | 1.00× |
| lazy-ruby | 3 | 4.019 | 3.710 | 4.030 | 0.181 | 3.920 | 4.139 | 42.7 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.544 | 0.437 | 1.168 | 0.293 | 0.689 | 0.529 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.797 | 0.450 | 1.119 | 0.269 | 0.769 | 0.774 | 141.9 | 0.68× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.655 | 0.555 | 0.789 | 0.117 | 0.666 | 0.646 | 142.1 | 1.00× |
| lazy-ruby | 3 | 3.824 | 3.271 | 3.839 | 0.324 | 3.645 | 3.818 | 126.9 | 0.17× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.624 | 0.620 | 0.643 | 0.009 | 0.628 | 0.613 | 83.0 | 1.00× |
| lazy-ruby | 5 | 0.622 | 0.613 | 0.643 | 0.012 | 0.623 | 0.608 | 83.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.614 | 0.611 | 0.615 | 0.002 | 0.614 | 0.606 | 82.8 | 1.00× |
| lazy-ruby | 3 | 3.276 | 3.215 | 3.342 | 0.064 | 3.278 | 3.392 | 47.2 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.114

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.161 | 0.156 | 0.164 | 0.003 | 0.161 | 0.156 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.158 | 0.155 | 0.161 | 0.002 | 0.158 | 0.156 | 68.3 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.163 | 0.161 | 0.164 | 0.002 | 0.162 | 0.156 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.554 | 0.543 | 0.554 | 0.006 | 0.550 | 0.578 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.268 | 0.264 | 0.269 | 0.002 | 0.267 | 0.266 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.277 | 0.273 | 0.285 | 0.004 | 0.278 | 0.266 | 68.3 | 0.97× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.271 | 0.269 | 0.273 | 0.002 | 0.271 | 0.266 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.666 | 0.665 | 0.675 | 0.005 | 0.669 | 0.719 | 58.8 | 0.41× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.197 | 0.195 | 0.204 | 0.004 | 0.199 | 0.203 | 109.4 | 1.00× |
| lazy-ruby | 5 | 0.200 | 0.196 | 0.205 | 0.004 | 0.200 | 0.203 | 109.4 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.205 | 0.203 | 0.210 | 0.003 | 0.206 | 0.219 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.566 | 0.566 | 0.582 | 0.009 | 0.572 | 0.594 | 100.6 | 0.36× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.339 | 0.334 | 0.342 | 0.003 | 0.339 | 0.328 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.339 | 0.338 | 0.342 | 0.002 | 0.339 | 0.344 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.344 | 0.343 | 0.349 | 0.003 | 0.345 | 0.344 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.726 | 0.718 | 0.729 | 0.006 | 0.725 | 0.734 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
