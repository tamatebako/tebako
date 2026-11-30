# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.228 | 0.236 | 0.003 | 0.233 | 0.232 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.234 | 0.228 | 0.292 | 0.027 | 0.244 | 0.230 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.229 | 0.229 | 0.230 | 0.000 | 0.230 | 0.228 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.372 | 2.361 | 2.408 | 0.024 | 2.380 | 2.496 | 49.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.436 | 0.434 | 0.438 | 0.002 | 0.435 | 0.435 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.434 | 0.432 | 0.438 | 0.003 | 0.434 | 0.433 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.436 | 0.435 | 0.436 | 0.000 | 0.436 | 0.435 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.564 | 2.559 | 2.582 | 0.012 | 2.568 | 2.700 | 49.2 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.259 | 0.261 | 0.001 | 0.259 | 0.257 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.257 | 0.261 | 0.002 | 0.259 | 0.257 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.261 | 0.259 | 0.261 | 0.001 | 0.260 | 0.259 | 180.4 | 1.00× |
| lazy-ruby | 3 | 2.387 | 2.387 | 2.389 | 0.001 | 2.388 | 2.523 | 157.0 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.417 | 0.413 | 0.421 | 0.003 | 0.417 | 0.415 | 102.1 | 1.00× |
| lazy-ruby | 5 | 0.415 | 0.411 | 0.419 | 0.003 | 0.414 | 0.413 | 102.0 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.415 | 0.412 | 0.417 | 0.002 | 0.415 | 0.414 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.559 | 2.553 | 2.567 | 0.007 | 2.560 | 2.694 | 62.3 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.184 | 0.182 | 0.209 | 0.013 | 0.193 | 0.182 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.188 | 0.182 | 0.198 | 0.006 | 0.189 | 0.186 | 79.7 | 0.98× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.184 | 0.181 | 0.184 | 0.001 | 0.183 | 0.183 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.332 | 4.292 | 4.376 | 0.042 | 4.333 | 4.352 | 47.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.341 | 0.338 | 0.361 | 0.010 | 0.347 | 0.340 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.338 | 0.336 | 0.352 | 0.008 | 0.342 | 0.336 | 80.1 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.343 | 0.329 | 0.346 | 0.009 | 0.340 | 0.342 | 79.6 | 1.00× |
| lazy-ruby | 3 | 4.520 | 4.494 | 4.588 | 0.049 | 4.534 | 4.540 | 51.4 | 0.08× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.219 | 0.249 | 0.013 | 0.232 | 0.228 | 188.6 | 1.00× |
| lazy-ruby | 5 | 0.225 | 0.217 | 0.236 | 0.007 | 0.226 | 0.225 | 189.0 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.225 | 0.221 | 0.230 | 0.004 | 0.225 | 0.225 | 188.6 | 1.00× |
| lazy-ruby | 3 | 4.438 | 4.321 | 4.484 | 0.084 | 4.415 | 4.456 | 157.7 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.319 | 0.315 | 0.323 | 0.003 | 0.319 | 0.319 | 112.1 | 1.00× |
| lazy-ruby | 5 | 0.319 | 0.317 | 0.324 | 0.003 | 0.320 | 0.318 | 112.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.321 | 0.319 | 0.321 | 0.001 | 0.321 | 0.319 | 112.0 | 1.00× |
| lazy-ruby | 3 | 4.463 | 4.430 | 4.482 | 0.026 | 4.458 | 4.502 | 65.1 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261122.193.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.234 | 0.228 | 0.238 | 0.004 | 0.234 | 0.233 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.234 | 0.238 | 0.001 | 0.236 | 0.234 | 72.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.236 | 0.234 | 0.238 | 0.002 | 0.236 | 0.235 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.244 | 2.243 | 2.253 | 0.006 | 2.246 | 2.356 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.444 | 0.443 | 0.446 | 0.002 | 0.444 | 0.442 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.444 | 0.442 | 0.445 | 0.001 | 0.443 | 0.443 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.444 | 0.444 | 0.446 | 0.001 | 0.445 | 0.444 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.443 | 2.434 | 2.457 | 0.012 | 2.445 | 2.555 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.257 | 0.257 | 0.259 | 0.001 | 0.258 | 0.257 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.258 | 0.257 | 0.259 | 0.001 | 0.258 | 0.256 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.257 | 0.257 | 0.257 | 0.000 | 0.257 | 0.256 | 182.5 | 1.00× |
| lazy-ruby | 3 | 2.266 | 2.244 | 2.266 | 0.013 | 2.259 | 2.377 | 156.4 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.424 | 0.423 | 0.428 | 0.002 | 0.424 | 0.423 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.425 | 0.423 | 0.430 | 0.003 | 0.425 | 0.423 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.428 | 0.427 | 0.428 | 0.000 | 0.428 | 0.426 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.439 | 2.428 | 2.446 | 0.009 | 2.437 | 2.549 | 62.7 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261122.23.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.305 | 0.304 | 0.307 | 0.001 | 0.305 | 0.304 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.307 | 0.306 | 0.308 | 0.001 | 0.307 | 0.305 | 75.0 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.307 | 0.305 | 0.307 | 0.001 | 0.306 | 0.305 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.846 | 7.836 | 7.858 | 0.011 | 7.847 | 7.832 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.455 | 0.459 | 0.002 | 0.457 | 0.456 | 75.4 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.456 | 0.458 | 0.001 | 0.457 | 0.456 | 75.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.460 | 0.459 | 0.461 | 0.001 | 0.460 | 0.459 | 75.3 | 1.00× |
| lazy-ruby | 3 | 7.978 | 7.973 | 7.988 | 0.008 | 7.980 | 7.973 | 49.7 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.333 | 0.332 | 0.337 | 0.002 | 0.335 | 0.333 | 185.8 | 1.00× |
| lazy-ruby | 5 | 0.336 | 0.333 | 0.338 | 0.002 | 0.336 | 0.334 | 185.5 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.337 | 0.334 | 0.338 | 0.002 | 0.337 | 0.336 | 185.6 | 1.00× |
| lazy-ruby | 3 | 7.898 | 7.858 | 7.915 | 0.029 | 7.890 | 7.887 | 156.0 | 0.04× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.560 | 0.560 | 0.562 | 0.001 | 0.561 | 0.559 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.561 | 0.560 | 0.561 | 0.000 | 0.561 | 0.559 | 105.2 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.565 | 0.564 | 0.569 | 0.003 | 0.566 | 0.563 | 105.4 | 1.00× |
| lazy-ruby | 3 | 8.083 | 8.078 | 8.102 | 0.013 | 8.088 | 8.069 | 62.9 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261123.0558.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.222 | 0.215 | 0.265 | 0.020 | 0.231 | 0.209 | 61.5 | 1.00× |
| lazy-ruby | 5 | 0.235 | 0.218 | 0.296 | 0.031 | 0.247 | 0.211 | 62.0 | 0.94× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.243 | 0.237 | 0.278 | 0.022 | 0.253 | 0.231 | 63.7 | 1.00× |
| lazy-ruby | 3 | 1.056 | 1.010 | 1.126 | 0.059 | 1.064 | 1.126 | 51.5 | 0.23× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.508 | 0.443 | 0.586 | 0.053 | 0.506 | 0.483 | 63.9 | 1.00× |
| lazy-ruby | 5 | 0.501 | 0.434 | 0.553 | 0.054 | 0.495 | 0.478 | 62.8 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.474 | 0.425 | 0.481 | 0.030 | 0.460 | 0.457 | 63.4 | 1.00× |
| lazy-ruby | 3 | 1.193 | 1.191 | 1.244 | 0.030 | 1.209 | 1.269 | 49.2 | 0.40× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.235 | 0.214 | 0.250 | 0.014 | 0.236 | 0.222 | 164.5 | 1.00× |
| lazy-ruby | 5 | 0.241 | 0.215 | 0.264 | 0.018 | 0.241 | 0.219 | 164.6 | 0.97× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.237 | 0.234 | 0.238 | 0.002 | 0.236 | 0.209 | 164.8 | 1.00× |
| lazy-ruby | 3 | 1.081 | 0.934 | 1.135 | 0.104 | 1.050 | 1.098 | 151.9 | 0.22× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.425 | 0.415 | 0.461 | 0.019 | 0.429 | 0.404 | 91.1 | 1.00× |
| lazy-ruby | 5 | 0.415 | 0.403 | 0.484 | 0.032 | 0.429 | 0.407 | 90.2 | 1.02× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.414 | 0.402 | 0.420 | 0.009 | 0.412 | 0.401 | 94.4 | 1.00× |
| lazy-ruby | 3 | 1.232 | 1.128 | 1.281 | 0.078 | 1.213 | 1.295 | 67.1 | 0.34× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.497 | 0.470 | 0.539 | 0.028 | 0.497 | 0.481 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.497 | 0.482 | 0.504 | 0.009 | 0.495 | 0.488 | 57.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.472 | 0.463 | 0.511 | 0.026 | 0.482 | 0.458 | 57.0 | 1.00× |
| lazy-ruby | 3 | 4.488 | 4.484 | 4.944 | 0.265 | 4.638 | 4.600 | 43.1 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.048 | 0.949 | 1.507 | 0.226 | 1.139 | 1.023 | 57.6 | 1.00× |
| lazy-ruby | 5 | 1.056 | 0.946 | 1.337 | 0.158 | 1.109 | 1.043 | 57.3 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 1.209 | 1.167 | 1.240 | 0.037 | 1.205 | 1.190 | 57.2 | 1.00× |
| lazy-ruby | 3 | 7.380 | 6.449 | 7.597 | 0.610 | 7.142 | 6.578 | 42.8 | 0.16× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.767 | 0.579 | 0.841 | 0.104 | 0.731 | 0.755 | 141.9 | 1.00× |
| lazy-ruby | 5 | 0.681 | 0.520 | 0.812 | 0.111 | 0.669 | 0.662 | 141.8 | 1.13× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.545 | 0.544 | 0.569 | 0.014 | 0.553 | 0.537 | 141.9 | 1.00× |
| lazy-ruby | 3 | 5.186 | 4.965 | 5.276 | 0.160 | 5.142 | 5.338 | 126.9 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 1.563 | 1.122 | 1.812 | 0.265 | 1.491 | 1.552 | 83.1 | 1.00× |
| lazy-ruby | 5 | 1.624 | 0.953 | 2.037 | 0.461 | 1.464 | 1.609 | 83.2 | 0.96× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 2.012 | 1.607 | 2.323 | 0.359 | 1.981 | 2.001 | 83.2 | 1.00× |
| lazy-ruby | 3 | 6.144 | 5.170 | 10.070 | 2.594 | 7.128 | 6.364 | 46.6 | 0.33× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261123.321.1
Versions: tebako 2.8.89

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.156 | 0.153 | 0.157 | 0.002 | 0.155 | 0.156 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.157 | 0.154 | 0.163 | 0.004 | 0.157 | 0.141 | 68.3 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.157 | 0.155 | 0.158 | 0.001 | 0.157 | 0.156 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.527 | 0.525 | 0.529 | 0.002 | 0.527 | 0.531 | 58.7 | 0.30× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.254 | 0.270 | 0.006 | 0.261 | 0.266 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.256 | 0.253 | 0.259 | 0.002 | 0.256 | 0.266 | 68.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.260 | 0.257 | 0.260 | 0.002 | 0.259 | 0.250 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.633 | 0.627 | 0.643 | 0.008 | 0.634 | 0.625 | 58.8 | 0.41× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.195 | 0.191 | 0.241 | 0.021 | 0.204 | 0.203 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.201 | 0.193 | 0.204 | 0.005 | 0.199 | 0.203 | 108.7 | 0.97× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.197 | 0.195 | 0.242 | 0.027 | 0.212 | 0.203 | 109.4 | 1.00× |
| lazy-ruby | 3 | 0.562 | 0.558 | 0.570 | 0.006 | 0.564 | 0.594 | 100.6 | 0.35× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.328 | 0.324 | 0.340 | 0.007 | 0.330 | 0.328 | 109.1 | 1.00× |
| lazy-ruby | 5 | 0.330 | 0.325 | 0.334 | 0.004 | 0.329 | 0.328 | 108.9 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.319 | 0.316 | 0.337 | 0.011 | 0.324 | 0.297 | 108.9 | 1.00× |
| lazy-ruby | 3 | 0.674 | 0.668 | 0.674 | 0.003 | 0.672 | 0.672 | 83.0 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
