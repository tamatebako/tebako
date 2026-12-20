# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.224 | 0.232 | 0.004 | 0.229 | 0.229 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.232 | 0.230 | 0.234 | 0.002 | 0.232 | 0.231 | 70.5 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.232 | 0.230 | 0.232 | 0.001 | 0.231 | 0.230 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.366 | 2.351 | 2.368 | 0.009 | 2.362 | 2.502 | 49.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.432 | 0.455 | 0.010 | 0.438 | 0.433 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.432 | 0.436 | 0.002 | 0.434 | 0.433 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.434 | 0.432 | 0.442 | 0.005 | 0.436 | 0.432 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.560 | 2.556 | 2.574 | 0.009 | 2.563 | 2.694 | 48.5 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.257 | 0.261 | 0.002 | 0.260 | 0.258 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.257 | 0.260 | 0.001 | 0.259 | 0.258 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.259 | 0.261 | 0.001 | 0.261 | 0.260 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.388 | 2.380 | 2.398 | 0.009 | 2.389 | 2.523 | 157.8 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.414 | 0.411 | 0.416 | 0.002 | 0.414 | 0.414 | 102.3 | 1.00× |
| lazy-ruby | 5 | 0.414 | 0.413 | 0.415 | 0.001 | 0.414 | 0.413 | 102.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.418 | 0.418 | 0.418 | 0.000 | 0.418 | 0.417 | 102.3 | 1.00× |
| lazy-ruby | 3 | 2.546 | 2.540 | 2.551 | 0.006 | 2.546 | 2.680 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.282 | 0.280 | 0.289 | 0.004 | 0.284 | 0.281 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.284 | 0.277 | 0.288 | 0.004 | 0.284 | 0.284 | 79.6 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.284 | 0.282 | 0.290 | 0.004 | 0.285 | 0.282 | 79.9 | 1.00× |
| lazy-ruby | 3 | 6.864 | 6.853 | 6.881 | 0.014 | 6.866 | 6.923 | 51.2 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.505 | 0.500 | 0.509 | 0.003 | 0.505 | 0.503 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.507 | 0.498 | 0.514 | 0.006 | 0.507 | 0.506 | 79.5 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.504 | 0.498 | 0.507 | 0.005 | 0.503 | 0.503 | 80.0 | 1.00× |
| lazy-ruby | 3 | 7.104 | 7.076 | 7.113 | 0.019 | 7.098 | 7.161 | 51.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.324 | 0.324 | 0.328 | 0.002 | 0.325 | 0.323 | 188.2 | 1.00× |
| lazy-ruby | 5 | 0.328 | 0.326 | 0.331 | 0.002 | 0.328 | 0.327 | 188.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.324 | 0.319 | 0.325 | 0.003 | 0.323 | 0.324 | 188.7 | 1.00× |
| lazy-ruby | 3 | 6.905 | 6.888 | 6.922 | 0.017 | 6.905 | 6.982 | 157.2 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.496 | 0.494 | 0.506 | 0.005 | 0.498 | 0.494 | 111.9 | 1.00× |
| lazy-ruby | 5 | 0.494 | 0.490 | 0.520 | 0.012 | 0.499 | 0.493 | 112.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.489 | 0.487 | 0.499 | 0.006 | 0.492 | 0.488 | 111.9 | 1.00× |
| lazy-ruby | 3 | 7.073 | 7.068 | 7.115 | 0.026 | 7.085 | 7.170 | 64.4 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.240 | 0.238 | 0.242 | 0.002 | 0.240 | 0.239 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.240 | 0.234 | 0.240 | 0.003 | 0.239 | 0.238 | 72.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.243 | 0.240 | 0.243 | 0.002 | 0.242 | 0.241 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.259 | 2.256 | 2.261 | 0.002 | 2.259 | 2.370 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.446 | 0.443 | 0.447 | 0.002 | 0.446 | 0.445 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.444 | 0.449 | 0.002 | 0.446 | 0.443 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.444 | 0.445 | 0.000 | 0.445 | 0.442 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.450 | 2.449 | 2.460 | 0.006 | 2.453 | 2.561 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.261 | 0.266 | 0.002 | 0.263 | 0.262 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.261 | 0.259 | 0.263 | 0.001 | 0.261 | 0.260 | 182.4 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.263 | 0.263 | 0.263 | 0.000 | 0.263 | 0.263 | 182.5 | 1.00× |
| lazy-ruby | 3 | 2.273 | 2.265 | 2.282 | 0.009 | 2.273 | 2.387 | 156.2 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.427 | 0.432 | 0.002 | 0.429 | 0.427 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.428 | 0.428 | 0.430 | 0.001 | 0.429 | 0.428 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.428 | 0.429 | 0.001 | 0.428 | 0.426 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.455 | 2.436 | 2.467 | 0.015 | 2.453 | 2.564 | 62.6 | 0.17× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.303 | 0.308 | 0.002 | 0.306 | 0.305 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.304 | 0.308 | 0.002 | 0.306 | 0.304 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.309 | 0.307 | 0.309 | 0.001 | 0.308 | 0.307 | 74.9 | 1.00× |
| lazy-ruby | 3 | 7.810 | 7.809 | 7.848 | 0.022 | 7.822 | 7.830 | 49.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.454 | 0.452 | 0.457 | 0.002 | 0.454 | 0.453 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.453 | 0.451 | 0.455 | 0.001 | 0.453 | 0.451 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.455 | 0.453 | 0.457 | 0.002 | 0.455 | 0.454 | 75.4 | 1.00× |
| lazy-ruby | 3 | 7.947 | 7.944 | 7.952 | 0.004 | 7.948 | 7.934 | 49.7 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.335 | 0.332 | 0.337 | 0.002 | 0.335 | 0.334 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.331 | 0.335 | 0.001 | 0.333 | 0.332 | 185.9 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.334 | 0.331 | 0.336 | 0.002 | 0.333 | 0.333 | 183.5 | 1.00× |
| lazy-ruby | 3 | 7.837 | 7.816 | 7.844 | 0.015 | 7.832 | 7.825 | 155.4 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.562 | 0.560 | 0.564 | 0.002 | 0.562 | 0.561 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.560 | 0.559 | 0.562 | 0.001 | 0.561 | 0.559 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.560 | 0.560 | 0.562 | 0.001 | 0.561 | 0.559 | 105.6 | 1.00× |
| lazy-ruby | 3 | 8.053 | 7.993 | 8.056 | 0.035 | 8.034 | 8.044 | 63.1 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.189 | 0.182 | 0.191 | 0.004 | 0.187 | 0.175 | 64.0 | 1.00× |
| lazy-ruby | 5 | 0.192 | 0.175 | 0.197 | 0.009 | 0.189 | 0.178 | 62.6 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.173 | 0.192 | 0.010 | 0.185 | 0.169 | 61.4 | 1.00× |
| lazy-ruby | 3 | 0.860 | 0.837 | 0.865 | 0.015 | 0.854 | 0.921 | 55.9 | 0.22× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.386 | 0.377 | 0.398 | 0.008 | 0.387 | 0.371 | 64.1 | 1.00× |
| lazy-ruby | 5 | 0.373 | 0.371 | 0.380 | 0.004 | 0.375 | 0.361 | 62.3 | 1.04× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.379 | 0.363 | 0.393 | 0.015 | 0.379 | 0.359 | 62.6 | 1.00× |
| lazy-ruby | 3 | 1.051 | 1.049 | 1.051 | 0.002 | 1.050 | 1.105 | 52.4 | 0.36× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.202 | 0.191 | 0.209 | 0.007 | 0.202 | 0.185 | 162.4 | 1.00× |
| lazy-ruby | 5 | 0.192 | 0.190 | 0.214 | 0.010 | 0.198 | 0.182 | 164.3 | 1.06× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.207 | 0.200 | 0.217 | 0.009 | 0.208 | 0.188 | 163.5 | 1.00× |
| lazy-ruby | 3 | 0.842 | 0.836 | 0.857 | 0.011 | 0.845 | 0.896 | 145.8 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.367 | 0.364 | 0.384 | 0.009 | 0.372 | 0.352 | 93.5 | 1.00× |
| lazy-ruby | 5 | 0.365 | 0.363 | 0.375 | 0.005 | 0.367 | 0.345 | 97.3 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.400 | 0.376 | 0.404 | 0.015 | 0.393 | 0.382 | 90.4 | 1.00× |
| lazy-ruby | 3 | 1.046 | 1.037 | 1.071 | 0.017 | 1.051 | 1.116 | 68.3 | 0.38× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.471 | 0.458 | 0.520 | 0.025 | 0.478 | 0.443 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.425 | 0.418 | 0.496 | 0.036 | 0.448 | 0.413 | 57.3 | 1.11× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.408 | 0.406 | 0.420 | 0.008 | 0.411 | 0.399 | 57.3 | 1.00× |
| lazy-ruby | 3 | 3.632 | 3.569 | 3.680 | 0.055 | 3.627 | 3.680 | 43.1 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.651 | 0.643 | 0.669 | 0.010 | 0.653 | 0.643 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.651 | 0.647 | 0.697 | 0.021 | 0.659 | 0.641 | 57.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.643 | 0.642 | 0.648 | 0.003 | 0.644 | 0.636 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.256 | 3.198 | 3.332 | 0.067 | 3.262 | 3.346 | 43.1 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.373 | 0.368 | 0.379 | 0.005 | 0.373 | 0.361 | 142.0 | 1.00× |
| lazy-ruby | 5 | 0.369 | 0.363 | 0.380 | 0.007 | 0.372 | 0.361 | 142.0 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.369 | 0.366 | 0.370 | 0.002 | 0.369 | 0.358 | 141.7 | 1.00× |
| lazy-ruby | 3 | 3.291 | 2.955 | 3.604 | 0.325 | 3.283 | 3.373 | 126.9 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.695 | 0.672 | 0.777 | 0.042 | 0.711 | 0.684 | 83.0 | 1.00× |
| lazy-ruby | 5 | 0.734 | 0.672 | 0.767 | 0.035 | 0.725 | 0.721 | 82.9 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.828 | 0.755 | 0.948 | 0.098 | 0.843 | 0.813 | 83.3 | 1.00× |
| lazy-ruby | 3 | 3.882 | 3.873 | 4.025 | 0.085 | 3.927 | 3.996 | 46.5 | 0.21× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.106

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.208 | 0.205 | 0.211 | 0.002 | 0.208 | 0.203 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.206 | 0.204 | 0.213 | 0.003 | 0.207 | 0.203 | 68.3 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.212 | 0.210 | 0.216 | 0.003 | 0.212 | 0.219 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.702 | 0.700 | 0.713 | 0.007 | 0.705 | 0.734 | 58.7 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.352 | 0.350 | 0.356 | 0.003 | 0.352 | 0.344 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.355 | 0.350 | 0.365 | 0.006 | 0.356 | 0.359 | 68.2 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.353 | 0.352 | 0.359 | 0.004 | 0.355 | 0.359 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.848 | 0.838 | 0.855 | 0.008 | 0.847 | 0.844 | 58.8 | 0.42× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.274 | 0.270 | 0.278 | 0.003 | 0.274 | 0.266 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.274 | 0.271 | 0.278 | 0.002 | 0.274 | 0.266 | 109.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.277 | 0.272 | 0.278 | 0.004 | 0.276 | 0.266 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.764 | 0.759 | 0.770 | 0.005 | 0.765 | 0.797 | 99.8 | 0.36× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.429 | 0.437 | 0.003 | 0.433 | 0.422 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.426 | 0.435 | 0.004 | 0.431 | 0.422 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.433 | 0.432 | 0.433 | 0.000 | 0.433 | 0.422 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.909 | 0.904 | 0.929 | 0.013 | 0.914 | 0.906 | 82.8 | 0.48× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
