# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.228 | 0.227 | 0.228 | 0.000 | 0.228 | 0.227 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.224 | 0.230 | 0.002 | 0.227 | 0.227 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.228 | 0.226 | 0.228 | 0.001 | 0.227 | 0.226 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.385 | 2.359 | 2.398 | 0.020 | 2.380 | 2.494 | 48.5 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.430 | 0.454 | 0.010 | 0.435 | 0.431 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.428 | 0.435 | 0.003 | 0.431 | 0.431 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.429 | 0.428 | 0.434 | 0.003 | 0.431 | 0.428 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.569 | 2.561 | 2.571 | 0.005 | 2.567 | 2.703 | 49.4 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.255 | 0.255 | 0.257 | 0.001 | 0.255 | 0.255 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.255 | 0.255 | 0.257 | 0.001 | 0.256 | 0.255 | 180.2 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.255 | 0.255 | 0.000 | 0.255 | 0.254 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.378 | 2.377 | 2.386 | 0.005 | 2.380 | 2.514 | 156.9 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.411 | 0.409 | 0.411 | 0.001 | 0.411 | 0.410 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.412 | 0.411 | 0.416 | 0.002 | 0.413 | 0.411 | 102.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.411 | 0.409 | 0.412 | 0.001 | 0.411 | 0.411 | 101.6 | 1.00× |
| lazy-ruby | 3 | 2.542 | 2.529 | 2.546 | 0.009 | 2.539 | 2.677 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.247 | 0.242 | 0.250 | 0.003 | 0.246 | 0.246 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.246 | 0.242 | 0.250 | 0.003 | 0.246 | 0.245 | 79.6 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.246 | 0.246 | 0.250 | 0.002 | 0.247 | 0.246 | 80.0 | 1.00× |
| lazy-ruby | 3 | 5.909 | 5.906 | 5.975 | 0.039 | 5.930 | 5.938 | 51.4 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.442 | 0.441 | 0.444 | 0.001 | 0.442 | 0.442 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.443 | 0.440 | 0.446 | 0.002 | 0.443 | 0.442 | 79.8 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.441 | 0.440 | 0.442 | 0.001 | 0.441 | 0.439 | 79.7 | 1.00× |
| lazy-ruby | 3 | 6.091 | 6.091 | 6.116 | 0.014 | 6.099 | 6.120 | 51.3 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.283 | 0.283 | 0.286 | 0.001 | 0.284 | 0.283 | 188.5 | 1.00× |
| lazy-ruby | 5 | 0.284 | 0.281 | 0.288 | 0.003 | 0.285 | 0.283 | 188.9 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.279 | 0.278 | 0.281 | 0.001 | 0.280 | 0.279 | 189.0 | 1.00× |
| lazy-ruby | 3 | 5.964 | 5.961 | 5.978 | 0.009 | 5.968 | 6.003 | 157.8 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.420 | 0.418 | 0.420 | 0.001 | 0.420 | 0.419 | 112.2 | 1.00× |
| lazy-ruby | 5 | 0.420 | 0.418 | 0.423 | 0.002 | 0.420 | 0.419 | 112.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.420 | 0.420 | 0.000 | 0.420 | 0.418 | 112.0 | 1.00× |
| lazy-ruby | 3 | 6.102 | 6.072 | 6.108 | 0.020 | 6.094 | 6.130 | 64.7 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.242 | 0.240 | 0.245 | 0.002 | 0.243 | 0.241 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.240 | 0.238 | 0.244 | 0.002 | 0.241 | 0.239 | 72.3 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.238 | 0.238 | 0.240 | 0.001 | 0.239 | 0.237 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.261 | 2.252 | 2.266 | 0.007 | 2.260 | 2.372 | 47.2 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.449 | 0.449 | 0.453 | 0.002 | 0.450 | 0.448 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.449 | 0.448 | 0.453 | 0.002 | 0.450 | 0.447 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.447 | 0.446 | 0.447 | 0.000 | 0.447 | 0.446 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.466 | 2.457 | 2.468 | 0.006 | 2.464 | 2.575 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.263 | 0.267 | 0.002 | 0.264 | 0.263 | 182.4 | 1.00× |
| lazy-ruby | 5 | 0.265 | 0.263 | 0.273 | 0.004 | 0.267 | 0.264 | 182.4 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.265 | 0.265 | 0.268 | 0.001 | 0.266 | 0.265 | 182.3 | 1.00× |
| lazy-ruby | 3 | 2.283 | 2.279 | 2.287 | 0.004 | 2.283 | 2.397 | 156.5 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.432 | 0.437 | 0.002 | 0.434 | 0.431 | 101.8 | 1.00× |
| lazy-ruby | 5 | 0.432 | 0.431 | 0.435 | 0.002 | 0.433 | 0.431 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.434 | 0.432 | 0.434 | 0.001 | 0.433 | 0.433 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.457 | 2.451 | 2.484 | 0.018 | 2.464 | 2.564 | 62.6 | 0.18× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.275 | 0.263 | 0.286 | 0.009 | 0.275 | 0.273 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.267 | 0.263 | 0.271 | 0.003 | 0.267 | 0.265 | 74.9 | 1.03× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.267 | 0.259 | 0.272 | 0.006 | 0.266 | 0.266 | 75.2 | 1.00× |
| lazy-ruby | 3 | 6.165 | 5.968 | 6.291 | 0.163 | 6.141 | 6.203 | 49.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.392 | 0.384 | 0.414 | 0.011 | 0.396 | 0.391 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.398 | 0.390 | 0.407 | 0.007 | 0.398 | 0.398 | 75.2 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.402 | 0.399 | 0.417 | 0.010 | 0.406 | 0.401 | 75.4 | 1.00× |
| lazy-ruby | 3 | 6.321 | 6.320 | 6.402 | 0.047 | 6.348 | 6.358 | 49.6 | 0.06× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.305 | 0.292 | 0.337 | 0.019 | 0.312 | 0.304 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.294 | 0.280 | 0.347 | 0.026 | 0.305 | 0.293 | 185.7 | 1.04× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.297 | 0.296 | 0.300 | 0.002 | 0.298 | 0.296 | 185.6 | 1.00× |
| lazy-ruby | 3 | 6.044 | 5.990 | 6.078 | 0.044 | 6.037 | 6.073 | 156.5 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.462 | 0.458 | 0.475 | 0.007 | 0.465 | 0.461 | 105.1 | 1.00× |
| lazy-ruby | 5 | 0.469 | 0.460 | 0.486 | 0.010 | 0.471 | 0.467 | 105.1 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.471 | 0.465 | 0.471 | 0.004 | 0.469 | 0.470 | 105.1 | 1.00× |
| lazy-ruby | 3 | 6.315 | 6.177 | 6.425 | 0.124 | 6.306 | 6.309 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.210 | 0.207 | 0.235 | 0.012 | 0.214 | 0.201 | 62.5 | 1.00× |
| lazy-ruby | 5 | 0.213 | 0.206 | 0.225 | 0.008 | 0.215 | 0.203 | 63.4 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.221 | 0.216 | 0.242 | 0.014 | 0.227 | 0.215 | 61.5 | 1.00× |
| lazy-ruby | 3 | 1.017 | 0.996 | 1.042 | 0.023 | 1.018 | 1.075 | 52.9 | 0.22× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.466 | 0.455 | 0.483 | 0.012 | 0.466 | 0.446 | 63.6 | 1.00× |
| lazy-ruby | 5 | 0.452 | 0.451 | 0.483 | 0.014 | 0.460 | 0.432 | 63.8 | 1.03× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.478 | 0.441 | 0.489 | 0.025 | 0.469 | 0.453 | 62.0 | 1.00× |
| lazy-ruby | 3 | 1.247 | 1.191 | 1.396 | 0.106 | 1.278 | 1.299 | 50.4 | 0.38× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.244 | 0.222 | 0.247 | 0.012 | 0.236 | 0.222 | 163.3 | 1.00× |
| lazy-ruby | 5 | 0.245 | 0.229 | 0.262 | 0.012 | 0.246 | 0.218 | 163.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.252 | 0.252 | 0.258 | 0.004 | 0.254 | 0.236 | 172.7 | 1.00× |
| lazy-ruby | 3 | 1.001 | 0.976 | 1.062 | 0.044 | 1.013 | 1.069 | 148.6 | 0.25× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.453 | 0.417 | 0.529 | 0.044 | 0.457 | 0.441 | 91.3 | 1.00× |
| lazy-ruby | 5 | 0.433 | 0.411 | 0.566 | 0.068 | 0.473 | 0.412 | 92.3 | 1.05× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.430 | 0.445 | 0.008 | 0.436 | 0.415 | 92.8 | 1.00× |
| lazy-ruby | 3 | 1.246 | 1.236 | 1.308 | 0.039 | 1.264 | 1.313 | 65.5 | 0.35× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.423 | 0.384 | 0.461 | 0.027 | 0.423 | 0.413 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.424 | 0.371 | 0.445 | 0.029 | 0.414 | 0.411 | 57.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.449 | 0.416 | 0.484 | 0.034 | 0.450 | 0.431 | 57.3 | 1.00× |
| lazy-ruby | 3 | 3.878 | 3.846 | 4.140 | 0.161 | 3.955 | 4.000 | 40.3 | 0.12× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.807 | 0.785 | 0.849 | 0.025 | 0.811 | 0.799 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.818 | 0.815 | 0.915 | 0.043 | 0.841 | 0.808 | 57.2 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.936 | 0.930 | 1.291 | 0.207 | 1.052 | 0.923 | 57.4 | 1.00× |
| lazy-ruby | 3 | 4.155 | 3.910 | 4.189 | 0.152 | 4.085 | 4.297 | 42.8 | 0.23× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.430 | 0.425 | 0.452 | 0.013 | 0.436 | 0.420 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.430 | 0.427 | 0.461 | 0.014 | 0.437 | 0.418 | 141.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.444 | 0.440 | 0.479 | 0.021 | 0.454 | 0.430 | 141.8 | 1.00× |
| lazy-ruby | 3 | 3.563 | 3.552 | 3.814 | 0.148 | 3.643 | 3.706 | 126.9 | 0.12× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.735 | 0.704 | 0.746 | 0.016 | 0.728 | 0.725 | 83.3 | 1.00× |
| lazy-ruby | 5 | 0.747 | 0.709 | 0.882 | 0.067 | 0.766 | 0.737 | 82.8 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.772 | 0.726 | 0.773 | 0.027 | 0.757 | 0.760 | 83.1 | 1.00× |
| lazy-ruby | 3 | 4.102 | 3.998 | 4.616 | 0.331 | 4.239 | 4.197 | 46.8 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.104

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.185 | 0.184 | 0.187 | 0.002 | 0.185 | 0.188 | 68.1 | 1.00× |
| lazy-ruby | 5 | 0.185 | 0.185 | 0.189 | 0.002 | 0.186 | 0.188 | 68.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.184 | 0.184 | 0.185 | 0.001 | 0.185 | 0.172 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.658 | 0.651 | 0.659 | 0.005 | 0.656 | 0.703 | 58.8 | 0.28× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.343 | 0.339 | 0.356 | 0.007 | 0.344 | 0.344 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.345 | 0.339 | 0.347 | 0.003 | 0.344 | 0.344 | 68.3 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.346 | 0.341 | 0.348 | 0.003 | 0.345 | 0.328 | 68.5 | 1.00× |
| lazy-ruby | 3 | 0.810 | 0.802 | 0.813 | 0.006 | 0.808 | 0.828 | 58.8 | 0.43× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.233 | 0.230 | 0.236 | 0.002 | 0.233 | 0.234 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.232 | 0.231 | 0.234 | 0.001 | 0.233 | 0.234 | 109.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.234 | 0.232 | 0.235 | 0.002 | 0.234 | 0.219 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.694 | 0.692 | 0.706 | 0.007 | 0.697 | 0.719 | 100.6 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.396 | 0.392 | 0.399 | 0.003 | 0.395 | 0.375 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.395 | 0.393 | 0.397 | 0.002 | 0.395 | 0.391 | 108.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.394 | 0.394 | 0.401 | 0.004 | 0.396 | 0.391 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.851 | 0.850 | 0.860 | 0.005 | 0.854 | 0.875 | 83.0 | 0.46× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
