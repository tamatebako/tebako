# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.232 | 0.228 | 0.232 | 0.002 | 0.231 | 0.230 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.232 | 0.224 | 0.232 | 0.004 | 0.230 | 0.230 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.228 | 0.226 | 0.228 | 0.001 | 0.227 | 0.226 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.355 | 2.351 | 2.370 | 0.010 | 2.358 | 2.490 | 49.0 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.435 | 0.430 | 0.445 | 0.005 | 0.436 | 0.433 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.430 | 0.436 | 0.003 | 0.433 | 0.432 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.435 | 0.434 | 0.435 | 0.000 | 0.434 | 0.433 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.573 | 2.566 | 2.586 | 0.010 | 2.575 | 2.708 | 49.2 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.258 | 0.261 | 0.001 | 0.260 | 0.258 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.257 | 0.260 | 0.001 | 0.259 | 0.258 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.257 | 0.262 | 0.002 | 0.259 | 0.259 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.406 | 2.404 | 2.409 | 0.003 | 2.406 | 2.542 | 156.7 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.412 | 0.410 | 0.420 | 0.004 | 0.414 | 0.411 | 102.3 | 1.00× |
| lazy-ruby | 5 | 0.410 | 0.409 | 0.418 | 0.004 | 0.412 | 0.408 | 102.3 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.410 | 0.410 | 0.412 | 0.001 | 0.410 | 0.409 | 102.3 | 1.00× |
| lazy-ruby | 3 | 2.537 | 2.533 | 2.548 | 0.008 | 2.540 | 2.671 | 62.1 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.286 | 0.284 | 0.301 | 0.007 | 0.289 | 0.285 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.286 | 0.282 | 0.294 | 0.005 | 0.286 | 0.284 | 79.6 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.290 | 0.286 | 0.290 | 0.002 | 0.289 | 0.288 | 79.9 | 1.00× |
| lazy-ruby | 3 | 6.866 | 6.861 | 6.911 | 0.028 | 6.880 | 6.926 | 51.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.510 | 0.502 | 0.525 | 0.009 | 0.512 | 0.508 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.504 | 0.502 | 0.529 | 0.011 | 0.509 | 0.503 | 80.0 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.502 | 0.500 | 0.504 | 0.002 | 0.502 | 0.500 | 79.6 | 1.00× |
| lazy-ruby | 3 | 7.041 | 7.007 | 7.050 | 0.023 | 7.033 | 7.100 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.326 | 0.322 | 0.326 | 0.002 | 0.325 | 0.324 | 188.4 | 1.00× |
| lazy-ruby | 5 | 0.324 | 0.318 | 0.327 | 0.004 | 0.323 | 0.323 | 188.6 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.328 | 0.326 | 0.329 | 0.001 | 0.327 | 0.327 | 188.4 | 1.00× |
| lazy-ruby | 3 | 6.913 | 6.874 | 6.947 | 0.036 | 6.911 | 6.973 | 157.3 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.491 | 0.491 | 0.494 | 0.002 | 0.492 | 0.490 | 111.8 | 1.00× |
| lazy-ruby | 5 | 0.487 | 0.485 | 0.492 | 0.003 | 0.488 | 0.486 | 111.8 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.499 | 0.499 | 0.501 | 0.001 | 0.500 | 0.498 | 111.8 | 1.00× |
| lazy-ruby | 3 | 7.014 | 6.997 | 7.058 | 0.031 | 7.023 | 7.090 | 64.7 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.235 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.234 | 0.234 | 0.236 | 0.001 | 0.235 | 0.233 | 72.2 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.234 | 0.234 | 0.236 | 0.001 | 0.235 | 0.233 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.234 | 2.232 | 2.247 | 0.008 | 2.238 | 2.346 | 47.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.445 | 0.441 | 0.447 | 0.003 | 0.445 | 0.445 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.443 | 0.443 | 0.447 | 0.002 | 0.444 | 0.442 | 72.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.443 | 0.443 | 0.445 | 0.001 | 0.444 | 0.442 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.447 | 2.444 | 2.448 | 0.002 | 2.446 | 2.558 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.261 | 0.259 | 0.265 | 0.002 | 0.262 | 0.260 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.259 | 0.274 | 0.006 | 0.263 | 0.260 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.259 | 0.262 | 0.001 | 0.261 | 0.260 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.268 | 2.261 | 2.273 | 0.006 | 2.267 | 2.381 | 156.3 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.426 | 0.430 | 0.002 | 0.428 | 0.426 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.428 | 0.428 | 0.430 | 0.001 | 0.429 | 0.427 | 101.7 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.426 | 0.429 | 0.001 | 0.428 | 0.427 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.442 | 2.437 | 2.444 | 0.003 | 2.441 | 2.553 | 62.8 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.240 | 0.238 | 0.253 | 0.008 | 0.244 | 0.238 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.248 | 0.246 | 0.250 | 0.002 | 0.248 | 0.246 | 75.2 | 0.97× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.244 | 0.242 | 0.252 | 0.005 | 0.246 | 0.243 | 75.0 | 1.00× |
| lazy-ruby | 3 | 5.511 | 5.474 | 5.806 | 0.182 | 5.597 | 5.551 | 47.9 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.365 | 0.358 | 0.375 | 0.008 | 0.366 | 0.364 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.365 | 0.350 | 0.376 | 0.010 | 0.364 | 0.362 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.371 | 0.367 | 0.375 | 0.004 | 0.371 | 0.370 | 75.2 | 1.00× |
| lazy-ruby | 3 | 5.757 | 5.729 | 5.903 | 0.093 | 5.796 | 5.753 | 49.8 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.269 | 0.259 | 0.273 | 0.005 | 0.268 | 0.268 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.271 | 0.262 | 0.277 | 0.006 | 0.269 | 0.270 | 185.7 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.260 | 0.254 | 0.274 | 0.010 | 0.263 | 0.259 | 186.0 | 1.00× |
| lazy-ruby | 3 | 5.568 | 5.424 | 5.650 | 0.114 | 5.547 | 5.567 | 153.8 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.431 | 0.427 | 0.448 | 0.009 | 0.434 | 0.429 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.427 | 0.418 | 0.437 | 0.007 | 0.427 | 0.426 | 105.2 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.425 | 0.421 | 0.431 | 0.005 | 0.426 | 0.423 | 105.4 | 1.00× |
| lazy-ruby | 3 | 5.738 | 5.641 | 5.801 | 0.081 | 5.727 | 5.734 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.212 | 0.207 | 0.249 | 0.018 | 0.218 | 0.203 | 62.8 | 1.00× |
| lazy-ruby | 5 | 0.222 | 0.206 | 0.239 | 0.012 | 0.222 | 0.205 | 62.8 | 0.95× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.228 | 0.217 | 0.229 | 0.006 | 0.225 | 0.207 | 61.4 | 1.00× |
| lazy-ruby | 3 | 0.932 | 0.926 | 0.957 | 0.016 | 0.938 | 0.999 | 46.3 | 0.24× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.431 | 0.427 | 0.439 | 0.006 | 0.433 | 0.412 | 62.1 | 1.00× |
| lazy-ruby | 5 | 0.437 | 0.399 | 0.448 | 0.019 | 0.429 | 0.417 | 61.5 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.439 | 0.457 | 0.009 | 0.448 | 0.426 | 61.7 | 1.00× |
| lazy-ruby | 3 | 1.197 | 1.174 | 1.202 | 0.015 | 1.191 | 1.255 | 51.9 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.233 | 0.212 | 0.242 | 0.011 | 0.230 | 0.212 | 162.8 | 1.00× |
| lazy-ruby | 5 | 0.237 | 0.216 | 0.262 | 0.018 | 0.237 | 0.212 | 163.8 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.244 | 0.236 | 0.262 | 0.013 | 0.248 | 0.229 | 168.8 | 1.00× |
| lazy-ruby | 3 | 0.972 | 0.963 | 1.045 | 0.045 | 0.993 | 1.024 | 150.4 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.405 | 0.459 | 0.021 | 0.433 | 0.411 | 90.7 | 1.00× |
| lazy-ruby | 5 | 0.449 | 0.406 | 0.467 | 0.024 | 0.440 | 0.422 | 92.7 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.399 | 0.396 | 0.405 | 0.005 | 0.400 | 0.381 | 90.3 | 1.00× |
| lazy-ruby | 3 | 1.134 | 1.113 | 1.257 | 0.078 | 1.168 | 1.202 | 64.2 | 0.35× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.538 | 0.527 | 0.544 | 0.006 | 0.537 | 0.525 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.530 | 0.511 | 0.547 | 0.014 | 0.532 | 0.520 | 57.1 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.543 | 0.511 | 0.567 | 0.028 | 0.540 | 0.527 | 57.7 | 1.00× |
| lazy-ruby | 3 | 5.017 | 4.988 | 6.067 | 0.615 | 5.357 | 5.213 | 42.9 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.139 | 0.992 | 1.194 | 0.082 | 1.110 | 1.124 | 57.4 | 1.00× |
| lazy-ruby | 5 | 1.047 | 0.997 | 1.484 | 0.204 | 1.123 | 1.037 | 57.1 | 1.09× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.158 | 1.018 | 1.320 | 0.151 | 1.166 | 1.142 | 57.4 | 1.00× |
| lazy-ruby | 3 | 5.811 | 5.457 | 5.951 | 0.255 | 5.740 | 5.778 | 42.9 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.652 | 0.619 | 0.676 | 0.024 | 0.645 | 0.639 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.685 | 0.595 | 0.699 | 0.042 | 0.667 | 0.662 | 141.9 | 0.95× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.633 | 0.621 | 0.642 | 0.010 | 0.632 | 0.618 | 141.7 | 1.00× |
| lazy-ruby | 3 | 5.397 | 5.024 | 5.645 | 0.313 | 5.355 | 5.466 | 127.0 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.004 | 0.965 | 1.211 | 0.098 | 1.040 | 0.994 | 83.0 | 1.00× |
| lazy-ruby | 5 | 1.041 | 0.966 | 1.065 | 0.038 | 1.030 | 1.029 | 82.9 | 0.97× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.164 | 1.051 | 1.354 | 0.153 | 1.189 | 1.152 | 82.9 | 1.00× |
| lazy-ruby | 3 | 5.459 | 5.380 | 5.593 | 0.108 | 5.477 | 5.625 | 46.8 | 0.21× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.113

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.222 | 0.251 | 0.011 | 0.235 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.226 | 0.244 | 0.009 | 0.233 | 0.234 | 68.3 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.229 | 0.236 | 0.003 | 0.233 | 0.266 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.793 | 0.789 | 0.833 | 0.024 | 0.805 | 0.828 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.417 | 0.389 | 0.426 | 0.016 | 0.410 | 0.406 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.424 | 0.418 | 0.440 | 0.008 | 0.425 | 0.422 | 68.3 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.431 | 0.420 | 0.432 | 0.007 | 0.428 | 0.406 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.999 | 0.992 | 1.008 | 0.008 | 1.000 | 1.000 | 58.7 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.305 | 0.295 | 0.328 | 0.013 | 0.308 | 0.312 | 109.2 | 1.00× |
| lazy-ruby | 5 | 0.295 | 0.288 | 0.318 | 0.012 | 0.298 | 0.312 | 109.3 | 1.03× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.308 | 0.308 | 0.331 | 0.013 | 0.316 | 0.312 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.818 | 0.799 | 0.822 | 0.012 | 0.813 | 0.828 | 100.5 | 0.38× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.510 | 0.487 | 0.516 | 0.011 | 0.506 | 0.500 | 108.7 | 1.00× |
| lazy-ruby | 5 | 0.509 | 0.477 | 0.529 | 0.020 | 0.504 | 0.500 | 108.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.518 | 0.514 | 0.541 | 0.015 | 0.525 | 0.516 | 109.1 | 1.00× |
| lazy-ruby | 3 | 1.097 | 1.073 | 1.097 | 0.013 | 1.089 | 1.109 | 83.0 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
