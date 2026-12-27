# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.164 | 0.162 | 0.166 | 0.001 | 0.164 | 0.163 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.164 | 0.164 | 0.166 | 0.001 | 0.164 | 0.162 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.164 | 0.164 | 0.166 | 0.001 | 0.164 | 0.164 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.098 | 2.058 | 2.101 | 0.024 | 2.086 | 2.186 | 48.2 | 0.08× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.329 | 0.329 | 0.341 | 0.006 | 0.333 | 0.328 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.329 | 0.327 | 0.358 | 0.013 | 0.335 | 0.329 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.329 | 0.327 | 0.329 | 0.001 | 0.328 | 0.327 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.228 | 2.207 | 2.250 | 0.022 | 2.228 | 2.315 | 48.5 | 0.15× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.182 | 0.180 | 0.182 | 0.001 | 0.182 | 0.181 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.180 | 0.180 | 0.182 | 0.001 | 0.181 | 0.180 | 180.2 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.180 | 0.180 | 0.180 | 0.000 | 0.180 | 0.180 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.072 | 2.071 | 2.072 | 0.001 | 2.072 | 2.162 | 156.9 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.298 | 0.298 | 0.300 | 0.001 | 0.299 | 0.298 | 102.3 | 1.00× |
| lazy-ruby | 5 | 0.298 | 0.298 | 0.300 | 0.001 | 0.299 | 0.297 | 102.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.300 | 0.298 | 0.300 | 0.001 | 0.299 | 0.298 | 102.2 | 1.00× |
| lazy-ruby | 3 | 2.190 | 2.178 | 2.194 | 0.009 | 2.187 | 2.281 | 62.7 | 0.14× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.232 | 0.228 | 0.236 | 0.003 | 0.232 | 0.230 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.230 | 0.228 | 0.234 | 0.003 | 0.230 | 0.229 | 79.8 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.227 | 0.226 | 0.228 | 0.001 | 0.227 | 0.226 | 80.1 | 1.00× |
| lazy-ruby | 3 | 5.370 | 5.354 | 5.457 | 0.055 | 5.394 | 5.420 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.397 | 0.393 | 0.407 | 0.005 | 0.398 | 0.395 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.395 | 0.395 | 0.410 | 0.007 | 0.398 | 0.394 | 79.7 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.398 | 0.397 | 0.400 | 0.002 | 0.398 | 0.396 | 79.8 | 1.00× |
| lazy-ruby | 3 | 5.552 | 5.439 | 5.640 | 0.100 | 5.544 | 5.602 | 51.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.265 | 0.263 | 0.272 | 0.004 | 0.266 | 0.264 | 188.5 | 1.00× |
| lazy-ruby | 5 | 0.266 | 0.264 | 0.270 | 0.003 | 0.266 | 0.265 | 188.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.260 | 0.262 | 0.001 | 0.261 | 0.260 | 188.5 | 1.00× |
| lazy-ruby | 3 | 5.500 | 5.338 | 5.537 | 0.106 | 5.458 | 5.551 | 157.6 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.397 | 0.393 | 0.403 | 0.004 | 0.396 | 0.395 | 111.9 | 1.00× |
| lazy-ruby | 5 | 0.395 | 0.393 | 0.399 | 0.002 | 0.396 | 0.394 | 112.1 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.391 | 0.391 | 0.393 | 0.001 | 0.391 | 0.389 | 111.8 | 1.00× |
| lazy-ruby | 3 | 5.552 | 5.499 | 5.719 | 0.115 | 5.590 | 5.601 | 65.0 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.232 | 0.239 | 0.003 | 0.236 | 0.234 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.239 | 0.234 | 0.239 | 0.002 | 0.237 | 0.236 | 72.3 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.237 | 0.236 | 0.238 | 0.001 | 0.237 | 0.236 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.246 | 2.245 | 2.260 | 0.009 | 2.250 | 2.357 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.447 | 0.441 | 0.456 | 0.005 | 0.447 | 0.445 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.445 | 0.441 | 0.453 | 0.005 | 0.446 | 0.444 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.446 | 0.444 | 0.453 | 0.005 | 0.447 | 0.444 | 72.4 | 1.00× |
| lazy-ruby | 3 | 2.465 | 2.459 | 2.467 | 0.004 | 2.464 | 2.577 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.262 | 0.261 | 0.264 | 0.001 | 0.263 | 0.261 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.263 | 0.262 | 0.266 | 0.002 | 0.263 | 0.262 | 182.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.262 | 0.262 | 0.264 | 0.001 | 0.263 | 0.262 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.276 | 2.266 | 2.287 | 0.010 | 2.276 | 2.390 | 156.5 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.429 | 0.428 | 0.433 | 0.002 | 0.430 | 0.428 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.422 | 0.437 | 0.006 | 0.430 | 0.431 | 101.7 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.424 | 0.423 | 0.427 | 0.002 | 0.425 | 0.423 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.424 | 2.418 | 2.434 | 0.008 | 2.425 | 2.536 | 62.5 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.305 | 0.304 | 0.309 | 0.002 | 0.306 | 0.304 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.306 | 0.304 | 0.307 | 0.001 | 0.306 | 0.304 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.304 | 0.304 | 0.309 | 0.002 | 0.306 | 0.304 | 75.1 | 1.00× |
| lazy-ruby | 3 | 7.811 | 7.809 | 7.845 | 0.020 | 7.822 | 7.796 | 49.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.452 | 0.458 | 0.002 | 0.455 | 0.454 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.453 | 0.452 | 0.455 | 0.001 | 0.454 | 0.452 | 75.2 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.454 | 0.454 | 0.455 | 0.001 | 0.454 | 0.452 | 75.0 | 1.00× |
| lazy-ruby | 3 | 7.938 | 7.919 | 7.943 | 0.013 | 7.934 | 7.922 | 49.9 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.337 | 0.331 | 0.340 | 0.003 | 0.336 | 0.335 | 185.6 | 1.00× |
| lazy-ruby | 5 | 0.335 | 0.332 | 0.339 | 0.003 | 0.335 | 0.333 | 185.5 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.334 | 0.332 | 0.336 | 0.002 | 0.334 | 0.333 | 185.3 | 1.00× |
| lazy-ruby | 3 | 7.821 | 7.804 | 7.828 | 0.012 | 7.818 | 7.810 | 156.0 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.564 | 0.559 | 0.565 | 0.002 | 0.563 | 0.562 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.562 | 0.556 | 0.563 | 0.003 | 0.560 | 0.560 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.562 | 0.561 | 0.564 | 0.002 | 0.563 | 0.561 | 105.3 | 1.00× |
| lazy-ruby | 3 | 8.046 | 8.040 | 8.047 | 0.004 | 8.044 | 8.033 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.220 | 0.247 | 0.011 | 0.236 | 0.223 | 62.4 | 1.00× |
| lazy-ruby | 5 | 0.214 | 0.207 | 0.241 | 0.016 | 0.221 | 0.203 | 61.5 | 1.09× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.222 | 0.201 | 0.223 | 0.012 | 0.215 | 0.204 | 63.0 | 1.00× |
| lazy-ruby | 3 | 1.060 | 1.026 | 1.080 | 0.027 | 1.056 | 1.134 | 50.6 | 0.21× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.418 | 0.416 | 0.464 | 0.021 | 0.427 | 0.398 | 61.7 | 1.00× |
| lazy-ruby | 5 | 0.423 | 0.411 | 0.442 | 0.012 | 0.423 | 0.400 | 61.6 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.422 | 0.405 | 0.445 | 0.020 | 0.424 | 0.401 | 61.3 | 1.00× |
| lazy-ruby | 3 | 1.205 | 1.181 | 1.236 | 0.028 | 1.208 | 1.263 | 52.6 | 0.35× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.246 | 0.226 | 0.386 | 0.074 | 0.286 | 0.232 | 163.3 | 1.00× |
| lazy-ruby | 5 | 0.298 | 0.231 | 0.509 | 0.112 | 0.318 | 0.277 | 163.0 | 0.83× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.325 | 0.301 | 0.362 | 0.031 | 0.329 | 0.300 | 163.4 | 1.00× |
| lazy-ruby | 3 | 1.119 | 1.079 | 1.204 | 0.064 | 1.134 | 1.186 | 154.1 | 0.29× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.438 | 0.543 | 0.042 | 0.470 | 0.436 | 92.9 | 1.00× |
| lazy-ruby | 5 | 0.473 | 0.442 | 0.530 | 0.036 | 0.475 | 0.451 | 91.7 | 0.96× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.421 | 0.412 | 0.454 | 0.022 | 0.429 | 0.415 | 102.4 | 1.00× |
| lazy-ruby | 3 | 1.174 | 1.167 | 1.220 | 0.028 | 1.187 | 1.252 | 68.5 | 0.36× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.425 | 0.412 | 0.465 | 0.020 | 0.434 | 0.412 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.430 | 0.419 | 0.472 | 0.021 | 0.437 | 0.418 | 57.1 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.389 | 0.386 | 0.404 | 0.009 | 0.393 | 0.377 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.528 | 3.373 | 3.708 | 0.167 | 3.536 | 3.646 | 43.1 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.766 | 0.731 | 0.809 | 0.035 | 0.770 | 0.751 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.777 | 0.732 | 0.842 | 0.040 | 0.779 | 0.759 | 57.2 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.758 | 0.756 | 0.777 | 0.012 | 0.764 | 0.751 | 57.5 | 1.00× |
| lazy-ruby | 3 | 3.870 | 3.837 | 4.084 | 0.134 | 3.930 | 3.989 | 43.1 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.460 | 0.427 | 0.482 | 0.022 | 0.454 | 0.440 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.451 | 0.444 | 0.477 | 0.013 | 0.457 | 0.436 | 141.7 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.435 | 0.426 | 0.444 | 0.009 | 0.435 | 0.421 | 141.7 | 1.00× |
| lazy-ruby | 3 | 3.701 | 3.530 | 3.810 | 0.141 | 3.680 | 3.720 | 126.7 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.711 | 0.687 | 0.801 | 0.044 | 0.728 | 0.702 | 83.2 | 1.00× |
| lazy-ruby | 5 | 0.750 | 0.731 | 0.859 | 0.051 | 0.769 | 0.739 | 82.9 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.735 | 0.670 | 0.833 | 0.082 | 0.746 | 0.678 | 83.2 | 1.00× |
| lazy-ruby | 3 | 3.742 | 3.722 | 3.924 | 0.112 | 3.796 | 3.868 | 46.9 | 0.20× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.111

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.217 | 0.215 | 0.217 | 0.001 | 0.216 | 0.203 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.220 | 0.216 | 0.224 | 0.004 | 0.219 | 0.219 | 68.3 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.222 | 0.220 | 0.228 | 0.004 | 0.223 | 0.203 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.735 | 0.729 | 0.745 | 0.008 | 0.736 | 0.750 | 58.8 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.371 | 0.369 | 0.375 | 0.002 | 0.371 | 0.359 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.376 | 0.370 | 0.383 | 0.005 | 0.377 | 0.375 | 68.3 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.372 | 0.370 | 0.373 | 0.001 | 0.372 | 0.391 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.890 | 0.886 | 0.923 | 0.020 | 0.899 | 0.891 | 58.8 | 0.42× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.292 | 0.289 | 0.296 | 0.003 | 0.293 | 0.297 | 108.6 | 1.00× |
| lazy-ruby | 5 | 0.287 | 0.286 | 0.288 | 0.001 | 0.287 | 0.281 | 109.3 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.292 | 0.291 | 0.294 | 0.001 | 0.292 | 0.281 | 108.9 | 1.00× |
| lazy-ruby | 3 | 0.798 | 0.795 | 0.807 | 0.006 | 0.800 | 0.797 | 100.6 | 0.37× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.451 | 0.449 | 0.451 | 0.001 | 0.451 | 0.438 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.446 | 0.446 | 0.453 | 0.003 | 0.448 | 0.453 | 108.8 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.452 | 0.451 | 0.452 | 0.001 | 0.452 | 0.453 | 109.3 | 1.00× |
| lazy-ruby | 3 | 0.959 | 0.956 | 0.980 | 0.013 | 0.965 | 1.000 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
