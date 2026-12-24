# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.225 | 0.224 | 0.226 | 0.001 | 0.225 | 0.224 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.224 | 0.223 | 0.228 | 0.002 | 0.225 | 0.223 | 70.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.224 | 0.224 | 0.224 | 0.000 | 0.224 | 0.222 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.355 | 2.328 | 2.355 | 0.016 | 2.346 | 2.488 | 49.2 | 0.09× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.427 | 0.426 | 0.430 | 0.002 | 0.428 | 0.425 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.427 | 0.426 | 0.428 | 0.001 | 0.427 | 0.427 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.427 | 0.425 | 0.436 | 0.006 | 0.430 | 0.427 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.543 | 2.535 | 2.556 | 0.011 | 2.545 | 2.678 | 48.7 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.251 | 0.250 | 0.253 | 0.001 | 0.251 | 0.251 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.251 | 0.249 | 0.253 | 0.001 | 0.251 | 0.250 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.251 | 0.250 | 0.253 | 0.001 | 0.251 | 0.251 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.374 | 2.373 | 2.379 | 0.003 | 2.375 | 2.508 | 158.0 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.413 | 0.409 | 0.413 | 0.002 | 0.411 | 0.411 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.411 | 0.409 | 0.411 | 0.001 | 0.410 | 0.409 | 102.0 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.411 | 0.409 | 0.412 | 0.001 | 0.411 | 0.409 | 102.3 | 1.00× |
| lazy-ruby | 3 | 2.539 | 2.530 | 2.541 | 0.006 | 2.537 | 2.674 | 61.9 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.201 | 0.201 | 0.205 | 0.002 | 0.202 | 0.201 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.201 | 0.201 | 0.203 | 0.001 | 0.202 | 0.201 | 79.8 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.201 | 0.201 | 0.201 | 0.000 | 0.201 | 0.200 | 80.0 | 1.00× |
| lazy-ruby | 3 | 4.974 | 4.952 | 4.982 | 0.016 | 4.969 | 5.007 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.373 | 0.369 | 0.375 | 0.002 | 0.372 | 0.371 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.371 | 0.371 | 0.373 | 0.001 | 0.372 | 0.371 | 79.7 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.371 | 0.371 | 0.375 | 0.002 | 0.373 | 0.369 | 79.7 | 1.00× |
| lazy-ruby | 3 | 5.143 | 5.141 | 5.158 | 0.009 | 5.147 | 5.170 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.241 | 0.238 | 0.244 | 0.003 | 0.241 | 0.240 | 188.6 | 1.00× |
| lazy-ruby | 5 | 0.239 | 0.238 | 0.243 | 0.002 | 0.240 | 0.238 | 188.6 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.237 | 0.237 | 0.239 | 0.001 | 0.237 | 0.237 | 188.5 | 1.00× |
| lazy-ruby | 3 | 5.019 | 5.005 | 5.036 | 0.015 | 5.020 | 5.045 | 158.1 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.353 | 0.350 | 0.357 | 0.003 | 0.353 | 0.351 | 112.2 | 1.00× |
| lazy-ruby | 5 | 0.352 | 0.351 | 0.355 | 0.002 | 0.352 | 0.352 | 112.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.353 | 0.350 | 0.357 | 0.004 | 0.353 | 0.352 | 112.1 | 1.00× |
| lazy-ruby | 3 | 5.135 | 5.131 | 5.139 | 0.004 | 5.135 | 5.161 | 64.7 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.234 | 0.238 | 0.002 | 0.237 | 0.235 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.234 | 0.244 | 0.004 | 0.238 | 0.236 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.236 | 0.236 | 0.000 | 0.236 | 0.236 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.245 | 2.239 | 2.247 | 0.004 | 2.244 | 2.353 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.445 | 0.449 | 0.002 | 0.447 | 0.446 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.447 | 0.445 | 0.455 | 0.004 | 0.449 | 0.445 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.444 | 0.449 | 0.002 | 0.446 | 0.444 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.458 | 2.456 | 2.467 | 0.006 | 2.460 | 2.566 | 47.2 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.259 | 0.268 | 0.003 | 0.263 | 0.262 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.263 | 0.259 | 0.266 | 0.003 | 0.263 | 0.262 | 182.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.263 | 0.261 | 0.263 | 0.001 | 0.262 | 0.262 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.274 | 2.267 | 2.277 | 0.005 | 2.273 | 2.385 | 156.3 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.428 | 0.426 | 0.431 | 0.002 | 0.429 | 0.428 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.430 | 0.432 | 0.001 | 0.431 | 0.430 | 101.7 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.430 | 0.432 | 0.001 | 0.431 | 0.430 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.425 | 2.423 | 2.456 | 0.018 | 2.435 | 2.537 | 62.8 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.251 | 0.249 | 0.254 | 0.002 | 0.251 | 0.249 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.251 | 0.247 | 0.253 | 0.002 | 0.250 | 0.249 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.251 | 0.249 | 0.251 | 0.001 | 0.250 | 0.249 | 75.3 | 1.00× |
| lazy-ruby | 3 | 5.804 | 5.775 | 5.980 | 0.111 | 5.853 | 5.806 | 49.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.421 | 0.414 | 0.441 | 0.010 | 0.424 | 0.418 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.419 | 0.418 | 0.424 | 0.002 | 0.420 | 0.418 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.418 | 0.418 | 0.420 | 0.001 | 0.419 | 0.416 | 75.5 | 1.00× |
| lazy-ruby | 3 | 5.999 | 5.949 | 6.010 | 0.033 | 5.986 | 6.000 | 49.8 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.289 | 0.287 | 0.291 | 0.002 | 0.288 | 0.287 | 185.6 | 1.00× |
| lazy-ruby | 5 | 0.286 | 0.283 | 0.292 | 0.004 | 0.286 | 0.285 | 185.7 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.285 | 0.285 | 0.285 | 0.000 | 0.285 | 0.282 | 185.5 | 1.00× |
| lazy-ruby | 3 | 5.891 | 5.851 | 5.920 | 0.035 | 5.887 | 5.892 | 156.2 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.448 | 0.448 | 0.449 | 0.000 | 0.448 | 0.447 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.452 | 0.447 | 0.456 | 0.004 | 0.451 | 0.450 | 105.3 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.445 | 0.448 | 0.001 | 0.446 | 0.445 | 105.3 | 1.00× |
| lazy-ruby | 3 | 6.058 | 5.961 | 6.198 | 0.119 | 6.073 | 6.059 | 63.1 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.190 | 0.183 | 0.198 | 0.005 | 0.190 | 0.170 | 62.9 | 1.00× |
| lazy-ruby | 5 | 0.191 | 0.183 | 0.203 | 0.007 | 0.191 | 0.170 | 64.0 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.195 | 0.193 | 0.201 | 0.004 | 0.197 | 0.174 | 64.5 | 1.00× |
| lazy-ruby | 3 | 0.847 | 0.830 | 0.883 | 0.027 | 0.853 | 0.914 | 52.6 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.374 | 0.366 | 0.426 | 0.024 | 0.384 | 0.362 | 63.0 | 1.00× |
| lazy-ruby | 5 | 0.382 | 0.361 | 0.403 | 0.017 | 0.384 | 0.369 | 62.6 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.381 | 0.375 | 0.394 | 0.010 | 0.383 | 0.361 | 62.8 | 1.00× |
| lazy-ruby | 3 | 1.021 | 1.000 | 1.066 | 0.034 | 1.029 | 1.078 | 52.6 | 0.37× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.217 | 0.202 | 0.219 | 0.007 | 0.213 | 0.196 | 164.3 | 1.00× |
| lazy-ruby | 5 | 0.207 | 0.190 | 0.233 | 0.021 | 0.211 | 0.188 | 164.7 | 1.05× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.210 | 0.202 | 0.220 | 0.009 | 0.211 | 0.200 | 166.5 | 1.00× |
| lazy-ruby | 3 | 0.844 | 0.836 | 0.870 | 0.018 | 0.850 | 0.908 | 147.4 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.359 | 0.352 | 0.367 | 0.006 | 0.360 | 0.344 | 90.8 | 1.00× |
| lazy-ruby | 5 | 0.364 | 0.362 | 0.386 | 0.011 | 0.371 | 0.357 | 92.3 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.375 | 0.366 | 0.381 | 0.007 | 0.374 | 0.354 | 91.1 | 1.00× |
| lazy-ruby | 3 | 1.012 | 0.979 | 1.066 | 0.044 | 1.019 | 1.067 | 70.1 | 0.37× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.335 | 0.318 | 0.454 | 0.059 | 0.368 | 0.322 | 57.3 | 1.00× |
| lazy-ruby | 5 | 0.328 | 0.319 | 0.414 | 0.039 | 0.346 | 0.322 | 57.4 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.338 | 0.327 | 0.346 | 0.009 | 0.337 | 0.320 | 57.7 | 1.00× |
| lazy-ruby | 3 | 3.237 | 3.029 | 3.281 | 0.135 | 3.182 | 3.323 | 42.9 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.657 | 0.647 | 0.685 | 0.015 | 0.661 | 0.644 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.654 | 0.643 | 0.663 | 0.008 | 0.653 | 0.648 | 57.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.646 | 0.641 | 0.648 | 0.003 | 0.645 | 0.635 | 57.6 | 1.00× |
| lazy-ruby | 3 | 3.284 | 3.267 | 3.520 | 0.141 | 3.357 | 3.363 | 43.0 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.376 | 0.367 | 0.419 | 0.022 | 0.384 | 0.359 | 141.8 | 1.00× |
| lazy-ruby | 5 | 0.373 | 0.370 | 0.393 | 0.010 | 0.379 | 0.363 | 141.8 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.374 | 0.374 | 0.379 | 0.003 | 0.376 | 0.365 | 141.6 | 1.00× |
| lazy-ruby | 3 | 2.907 | 2.900 | 2.920 | 0.010 | 2.909 | 3.015 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.606 | 0.596 | 0.649 | 0.021 | 0.611 | 0.590 | 83.2 | 1.00× |
| lazy-ruby | 5 | 0.611 | 0.591 | 0.661 | 0.029 | 0.621 | 0.595 | 82.9 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.597 | 0.595 | 0.603 | 0.004 | 0.598 | 0.587 | 83.4 | 1.00× |
| lazy-ruby | 3 | 3.256 | 3.217 | 3.302 | 0.043 | 3.258 | 3.346 | 47.3 | 0.18× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.110

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.187 | 0.185 | 0.192 | 0.003 | 0.187 | 0.172 | 68.2 | 1.00× |
| lazy-ruby | 5 | 0.187 | 0.184 | 0.191 | 0.003 | 0.187 | 0.188 | 68.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.194 | 0.189 | 0.196 | 0.004 | 0.193 | 0.188 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.660 | 0.659 | 0.675 | 0.009 | 0.664 | 0.703 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.344 | 0.342 | 0.348 | 0.002 | 0.344 | 0.344 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.347 | 0.342 | 0.358 | 0.007 | 0.349 | 0.359 | 68.1 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.343 | 0.341 | 0.346 | 0.003 | 0.343 | 0.344 | 68.3 | 1.00× |
| lazy-ruby | 3 | 0.816 | 0.815 | 0.818 | 0.001 | 0.816 | 0.828 | 58.5 | 0.42× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.239 | 0.234 | 0.257 | 0.009 | 0.241 | 0.250 | 109.4 | 1.00× |
| lazy-ruby | 5 | 0.235 | 0.233 | 0.238 | 0.002 | 0.235 | 0.234 | 109.3 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.233 | 0.234 | 0.000 | 0.233 | 0.234 | 109.6 | 1.00× |
| lazy-ruby | 3 | 0.695 | 0.693 | 0.748 | 0.031 | 0.712 | 0.719 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.399 | 0.395 | 0.402 | 0.003 | 0.399 | 0.406 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.399 | 0.397 | 0.400 | 0.002 | 0.399 | 0.391 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.401 | 0.399 | 0.401 | 0.001 | 0.400 | 0.391 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.863 | 0.860 | 0.866 | 0.003 | 0.863 | 0.875 | 82.8 | 0.46× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
