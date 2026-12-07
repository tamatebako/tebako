# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.228 | 0.228 | 0.234 | 0.003 | 0.230 | 0.227 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.226 | 0.234 | 0.004 | 0.230 | 0.227 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.234 | 0.236 | 0.001 | 0.235 | 0.234 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.360 | 2.354 | 2.371 | 0.009 | 2.362 | 2.494 | 49.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.435 | 0.432 | 0.436 | 0.002 | 0.434 | 0.433 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.430 | 0.436 | 0.003 | 0.434 | 0.433 | 70.5 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.436 | 0.432 | 0.442 | 0.005 | 0.437 | 0.434 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.584 | 2.584 | 2.592 | 0.005 | 2.587 | 2.719 | 48.5 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.257 | 0.257 | 0.259 | 0.001 | 0.257 | 0.257 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.257 | 0.257 | 0.258 | 0.001 | 0.257 | 0.257 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.257 | 0.255 | 0.261 | 0.003 | 0.258 | 0.255 | 180.3 | 1.00× |
| lazy-ruby | 3 | 2.386 | 2.376 | 2.389 | 0.006 | 2.384 | 2.522 | 157.6 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.415 | 0.409 | 0.418 | 0.003 | 0.415 | 0.415 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.415 | 0.411 | 0.416 | 0.002 | 0.414 | 0.413 | 101.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.418 | 0.416 | 0.418 | 0.001 | 0.417 | 0.417 | 102.1 | 1.00× |
| lazy-ruby | 3 | 2.556 | 2.548 | 2.562 | 0.007 | 2.555 | 2.690 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.185 | 0.183 | 0.190 | 0.003 | 0.187 | 0.183 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.185 | 0.182 | 0.188 | 0.002 | 0.185 | 0.183 | 79.7 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.183 | 0.180 | 0.184 | 0.002 | 0.182 | 0.182 | 80.0 | 1.00× |
| lazy-ruby | 3 | 4.455 | 4.454 | 4.465 | 0.006 | 4.458 | 4.475 | 51.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.335 | 0.334 | 0.338 | 0.002 | 0.336 | 0.334 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.334 | 0.333 | 0.335 | 0.001 | 0.334 | 0.333 | 79.9 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.339 | 0.334 | 0.340 | 0.003 | 0.338 | 0.338 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.606 | 4.590 | 4.615 | 0.012 | 4.604 | 4.627 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.212 | 0.207 | 0.215 | 0.003 | 0.211 | 0.211 | 188.5 | 1.00× |
| lazy-ruby | 5 | 0.213 | 0.207 | 0.215 | 0.003 | 0.212 | 0.212 | 188.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.212 | 0.210 | 0.213 | 0.002 | 0.212 | 0.210 | 188.4 | 1.00× |
| lazy-ruby | 3 | 4.481 | 4.481 | 4.487 | 0.003 | 4.483 | 4.505 | 157.5 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.314 | 0.311 | 0.315 | 0.002 | 0.313 | 0.312 | 112.1 | 1.00× |
| lazy-ruby | 5 | 0.313 | 0.312 | 0.314 | 0.001 | 0.313 | 0.312 | 112.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.312 | 0.311 | 0.314 | 0.002 | 0.312 | 0.312 | 111.6 | 1.00× |
| lazy-ruby | 3 | 4.602 | 4.594 | 4.603 | 0.005 | 4.600 | 4.622 | 64.9 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.236 | 0.238 | 0.001 | 0.237 | 0.235 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.234 | 0.242 | 0.003 | 0.238 | 0.234 | 72.2 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.238 | 0.236 | 0.240 | 0.002 | 0.238 | 0.238 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.250 | 2.250 | 2.265 | 0.009 | 2.255 | 2.361 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.446 | 0.442 | 0.447 | 0.002 | 0.445 | 0.445 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.446 | 0.442 | 0.449 | 0.003 | 0.445 | 0.444 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.446 | 0.445 | 0.450 | 0.003 | 0.447 | 0.444 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.478 | 2.453 | 2.483 | 0.016 | 2.471 | 2.589 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.267 | 0.261 | 0.271 | 0.004 | 0.267 | 0.266 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.267 | 0.261 | 0.269 | 0.003 | 0.266 | 0.266 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.265 | 0.265 | 0.269 | 0.002 | 0.266 | 0.264 | 182.5 | 1.00× |
| lazy-ruby | 3 | 2.284 | 2.278 | 2.291 | 0.006 | 2.284 | 2.397 | 156.4 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.434 | 0.433 | 0.436 | 0.001 | 0.434 | 0.433 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.436 | 0.432 | 0.437 | 0.002 | 0.435 | 0.434 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.426 | 0.424 | 0.427 | 0.002 | 0.426 | 0.425 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.429 | 2.421 | 2.458 | 0.020 | 2.436 | 2.540 | 62.3 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.304 | 0.301 | 0.306 | 0.002 | 0.303 | 0.303 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.303 | 0.302 | 0.309 | 0.003 | 0.305 | 0.301 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.306 | 0.304 | 0.309 | 0.002 | 0.306 | 0.304 | 75.0 | 1.00× |
| lazy-ruby | 3 | 7.786 | 7.775 | 7.789 | 0.007 | 7.783 | 7.781 | 49.5 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.452 | 0.450 | 0.454 | 0.001 | 0.452 | 0.451 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.454 | 0.451 | 0.458 | 0.003 | 0.454 | 0.452 | 75.0 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.450 | 0.449 | 0.451 | 0.001 | 0.450 | 0.449 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.926 | 7.877 | 7.954 | 0.039 | 7.919 | 7.922 | 49.7 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.330 | 0.329 | 0.334 | 0.003 | 0.332 | 0.329 | 185.5 | 1.00× |
| lazy-ruby | 5 | 0.330 | 0.327 | 0.333 | 0.002 | 0.330 | 0.329 | 185.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.330 | 0.330 | 0.331 | 0.001 | 0.331 | 0.330 | 185.9 | 1.00× |
| lazy-ruby | 3 | 7.788 | 7.778 | 7.823 | 0.023 | 7.796 | 7.782 | 155.5 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.558 | 0.555 | 0.559 | 0.001 | 0.557 | 0.557 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.559 | 0.557 | 0.562 | 0.002 | 0.559 | 0.557 | 105.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.558 | 0.557 | 0.558 | 0.001 | 0.558 | 0.556 | 105.6 | 1.00× |
| lazy-ruby | 3 | 8.040 | 8.001 | 8.043 | 0.023 | 8.028 | 8.032 | 62.9 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.207 | 0.200 | 0.220 | 0.007 | 0.209 | 0.191 | 61.4 | 1.00× |
| lazy-ruby | 5 | 0.209 | 0.192 | 0.237 | 0.017 | 0.213 | 0.189 | 62.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.222 | 0.204 | 0.223 | 0.011 | 0.216 | 0.199 | 62.0 | 1.00× |
| lazy-ruby | 3 | 0.959 | 0.938 | 0.966 | 0.014 | 0.954 | 1.015 | 51.9 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.427 | 0.409 | 0.526 | 0.048 | 0.441 | 0.404 | 62.9 | 1.00× |
| lazy-ruby | 5 | 0.420 | 0.406 | 0.443 | 0.014 | 0.421 | 0.402 | 62.2 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.446 | 0.428 | 0.462 | 0.017 | 0.445 | 0.424 | 63.0 | 1.00× |
| lazy-ruby | 3 | 1.155 | 1.143 | 1.188 | 0.023 | 1.162 | 1.238 | 53.1 | 0.39× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.245 | 0.221 | 0.286 | 0.025 | 0.245 | 0.225 | 164.3 | 1.00× |
| lazy-ruby | 5 | 0.229 | 0.214 | 0.239 | 0.009 | 0.228 | 0.219 | 163.8 | 1.07× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.210 | 0.206 | 0.210 | 0.003 | 0.209 | 0.196 | 162.8 | 1.00× |
| lazy-ruby | 3 | 0.996 | 0.951 | 0.999 | 0.027 | 0.982 | 1.064 | 147.4 | 0.21× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.433 | 0.394 | 1.019 | 0.267 | 0.543 | 0.419 | 92.3 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.395 | 0.471 | 0.027 | 0.431 | 0.412 | 93.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.434 | 0.408 | 0.446 | 0.019 | 0.429 | 0.428 | 91.0 | 1.00× |
| lazy-ruby | 3 | 1.155 | 1.085 | 1.169 | 0.045 | 1.137 | 1.178 | 64.4 | 0.38× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.667 | 0.606 | 1.137 | 0.223 | 0.742 | 0.653 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.652 | 0.592 | 0.707 | 0.048 | 0.644 | 0.637 | 57.1 | 1.02× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.683 | 0.620 | 0.788 | 0.085 | 0.697 | 0.672 | 57.2 | 1.00× |
| lazy-ruby | 3 | 6.023 | 5.924 | 6.165 | 0.121 | 6.037 | 6.241 | 42.6 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.365 | 1.203 | 1.746 | 0.210 | 1.417 | 1.353 | 57.2 | 1.00× |
| lazy-ruby | 5 | 1.398 | 1.193 | 1.609 | 0.192 | 1.402 | 1.380 | 57.2 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.314 | 1.223 | 1.318 | 0.054 | 1.285 | 1.297 | 57.4 | 1.00× |
| lazy-ruby | 3 | 6.848 | 6.270 | 7.218 | 0.478 | 6.779 | 6.970 | 42.7 | 0.19× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.795 | 0.689 | 1.041 | 0.170 | 0.853 | 0.785 | 141.9 | 1.00× |
| lazy-ruby | 5 | 0.831 | 0.640 | 1.637 | 0.412 | 1.000 | 0.806 | 141.7 | 0.96× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.761 | 0.760 | 0.775 | 0.008 | 0.765 | 0.750 | 141.8 | 1.00× |
| lazy-ruby | 3 | 5.679 | 5.380 | 6.362 | 0.503 | 5.807 | 5.884 | 126.7 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.205 | 1.028 | 1.420 | 0.140 | 1.213 | 1.193 | 83.0 | 1.00× |
| lazy-ruby | 5 | 1.176 | 1.087 | 1.357 | 0.110 | 1.205 | 1.160 | 83.1 | 1.02× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.235 | 1.069 | 1.413 | 0.172 | 1.239 | 1.217 | 83.1 | 1.00× |
| lazy-ruby | 3 | 6.761 | 6.064 | 6.881 | 0.441 | 6.569 | 6.829 | 46.5 | 0.18× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.94

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.237 | 0.235 | 0.239 | 0.001 | 0.237 | 0.234 | 68.1 | 1.00× |
| lazy-ruby | 5 | 0.234 | 0.233 | 0.244 | 0.004 | 0.236 | 0.234 | 68.2 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.233 | 0.244 | 0.006 | 0.238 | 0.234 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.805 | 0.793 | 0.812 | 0.009 | 0.803 | 0.844 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.461 | 0.453 | 0.465 | 0.005 | 0.459 | 0.453 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.454 | 0.467 | 0.005 | 0.460 | 0.453 | 68.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.456 | 0.454 | 0.463 | 0.005 | 0.458 | 0.453 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.033 | 1.031 | 1.034 | 0.001 | 1.033 | 1.062 | 58.8 | 0.44× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.292 | 0.285 | 0.294 | 0.003 | 0.291 | 0.297 | 109.5 | 1.00× |
| lazy-ruby | 5 | 0.285 | 0.284 | 0.286 | 0.001 | 0.285 | 0.281 | 109.3 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.287 | 0.286 | 0.299 | 0.007 | 0.291 | 0.281 | 109.4 | 1.00× |
| lazy-ruby | 3 | 0.853 | 0.853 | 0.857 | 0.003 | 0.855 | 0.875 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.503 | 0.499 | 0.521 | 0.009 | 0.506 | 0.500 | 109.0 | 1.00× |
| lazy-ruby | 5 | 0.502 | 0.501 | 0.512 | 0.004 | 0.504 | 0.500 | 109.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.504 | 0.501 | 0.507 | 0.003 | 0.504 | 0.500 | 109.0 | 1.00× |
| lazy-ruby | 3 | 1.066 | 1.065 | 1.069 | 0.002 | 1.067 | 1.109 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
