# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.230 | 0.228 | 0.230 | 0.001 | 0.229 | 0.228 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.228 | 0.228 | 0.230 | 0.001 | 0.229 | 0.227 | 70.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.230 | 0.228 | 0.232 | 0.002 | 0.230 | 0.228 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.376 | 2.362 | 2.388 | 0.013 | 2.375 | 2.511 | 49.2 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.432 | 0.430 | 0.432 | 0.001 | 0.431 | 0.430 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.431 | 0.430 | 0.445 | 0.006 | 0.434 | 0.430 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.432 | 0.430 | 0.434 | 0.002 | 0.432 | 0.431 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.576 | 2.564 | 2.588 | 0.012 | 2.576 | 2.713 | 49.4 | 0.17× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.255 | 0.255 | 0.257 | 0.001 | 0.256 | 0.255 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.255 | 0.255 | 0.257 | 0.001 | 0.255 | 0.255 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.255 | 0.257 | 0.001 | 0.256 | 0.255 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.401 | 2.398 | 2.402 | 0.002 | 2.400 | 2.539 | 156.0 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.413 | 0.412 | 0.414 | 0.001 | 0.413 | 0.412 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.413 | 0.411 | 0.416 | 0.002 | 0.413 | 0.412 | 102.0 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.413 | 0.411 | 0.414 | 0.001 | 0.413 | 0.412 | 102.2 | 1.00× |
| lazy-ruby | 3 | 2.559 | 2.554 | 2.560 | 0.003 | 2.558 | 2.696 | 62.4 | 0.16× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.181 | 0.177 | 0.184 | 0.002 | 0.181 | 0.181 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.180 | 0.180 | 0.182 | 0.001 | 0.180 | 0.179 | 79.9 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.180 | 0.179 | 0.180 | 0.001 | 0.180 | 0.179 | 79.9 | 1.00× |
| lazy-ruby | 3 | 4.446 | 4.431 | 4.473 | 0.021 | 4.450 | 4.469 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.334 | 0.333 | 0.336 | 0.001 | 0.334 | 0.333 | 80.0 | 1.00× |
| lazy-ruby | 5 | 0.335 | 0.333 | 0.337 | 0.002 | 0.335 | 0.334 | 80.1 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.336 | 0.335 | 0.336 | 0.001 | 0.336 | 0.335 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.601 | 4.579 | 4.608 | 0.015 | 4.596 | 4.628 | 51.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.214 | 0.211 | 0.217 | 0.003 | 0.214 | 0.212 | 188.7 | 1.00× |
| lazy-ruby | 5 | 0.214 | 0.213 | 0.215 | 0.001 | 0.214 | 0.213 | 188.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.214 | 0.210 | 0.215 | 0.003 | 0.213 | 0.212 | 188.9 | 1.00× |
| lazy-ruby | 3 | 4.482 | 4.457 | 4.486 | 0.016 | 4.475 | 4.505 | 157.8 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.317 | 0.314 | 0.319 | 0.002 | 0.317 | 0.316 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.315 | 0.314 | 0.318 | 0.001 | 0.316 | 0.314 | 112.3 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.311 | 0.310 | 0.313 | 0.001 | 0.312 | 0.311 | 112.5 | 1.00× |
| lazy-ruby | 3 | 4.584 | 4.579 | 4.586 | 0.004 | 4.583 | 4.604 | 64.9 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.170 | 0.170 | 0.172 | 0.001 | 0.170 | 0.169 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.170 | 0.166 | 0.172 | 0.002 | 0.170 | 0.169 | 72.4 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.170 | 0.170 | 0.170 | 0.000 | 0.170 | 0.168 | 72.2 | 1.00× |
| lazy-ruby | 3 | 1.968 | 1.911 | 1.976 | 0.035 | 1.952 | 2.028 | 47.3 | 0.09× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.350 | 0.401 | 0.023 | 0.360 | 0.349 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.350 | 0.350 | 0.350 | 0.000 | 0.350 | 0.349 | 72.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.350 | 0.350 | 0.350 | 0.000 | 0.350 | 0.349 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.145 | 2.131 | 2.183 | 0.027 | 2.153 | 2.216 | 47.2 | 0.16× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.189 | 0.188 | 0.189 | 0.000 | 0.189 | 0.187 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.189 | 0.189 | 0.189 | 0.000 | 0.189 | 0.187 | 182.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.188 | 0.189 | 0.000 | 0.189 | 0.187 | 182.4 | 1.00× |
| lazy-ruby | 3 | 1.986 | 1.964 | 1.993 | 0.015 | 1.981 | 2.080 | 155.7 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.313 | 0.311 | 0.315 | 0.001 | 0.313 | 0.311 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.311 | 0.311 | 0.313 | 0.001 | 0.311 | 0.311 | 101.7 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.313 | 0.311 | 0.313 | 0.001 | 0.312 | 0.311 | 101.7 | 1.00× |
| lazy-ruby | 3 | 2.061 | 2.060 | 2.087 | 0.015 | 2.069 | 2.175 | 62.8 | 0.15× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.274 | 0.263 | 0.290 | 0.010 | 0.276 | 0.273 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.282 | 0.271 | 0.282 | 0.006 | 0.278 | 0.280 | 75.1 | 0.97× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.259 | 0.255 | 0.261 | 0.003 | 0.258 | 0.257 | 75.1 | 1.00× |
| lazy-ruby | 3 | 6.229 | 6.134 | 6.360 | 0.114 | 6.241 | 6.228 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.411 | 0.403 | 0.417 | 0.005 | 0.411 | 0.409 | 75.0 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.417 | 0.424 | 0.003 | 0.420 | 0.417 | 75.1 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.409 | 0.401 | 0.415 | 0.007 | 0.408 | 0.408 | 75.3 | 1.00× |
| lazy-ruby | 3 | 6.275 | 6.275 | 6.327 | 0.030 | 6.292 | 6.271 | 49.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.300 | 0.290 | 0.302 | 0.005 | 0.298 | 0.299 | 185.4 | 1.00× |
| lazy-ruby | 5 | 0.294 | 0.288 | 0.303 | 0.005 | 0.295 | 0.293 | 185.3 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.291 | 0.284 | 0.296 | 0.006 | 0.290 | 0.291 | 186.4 | 1.00× |
| lazy-ruby | 3 | 6.208 | 6.192 | 6.258 | 0.035 | 6.219 | 6.207 | 156.4 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.497 | 0.491 | 0.507 | 0.006 | 0.497 | 0.495 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.483 | 0.473 | 0.495 | 0.009 | 0.485 | 0.482 | 105.0 | 1.03× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.470 | 0.467 | 0.480 | 0.007 | 0.472 | 0.469 | 105.6 | 1.00× |
| lazy-ruby | 3 | 6.217 | 6.161 | 6.497 | 0.180 | 6.292 | 6.254 | 63.1 | 0.08× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.480 | 0.461 | 0.527 | 0.030 | 0.493 | 0.471 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.487 | 0.454 | 0.512 | 0.028 | 0.484 | 0.479 | 57.0 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.569 | 0.562 | 0.580 | 0.009 | 0.570 | 0.535 | 57.5 | 1.00× |
| lazy-ruby | 3 | 4.563 | 4.178 | 4.587 | 0.230 | 4.443 | 4.719 | 42.6 | 0.12× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.941 | 0.903 | 0.986 | 0.030 | 0.941 | 0.929 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.927 | 0.881 | 1.110 | 0.091 | 0.952 | 0.914 | 57.2 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.964 | 0.923 | 0.988 | 0.033 | 0.958 | 0.955 | 57.1 | 1.00× |
| lazy-ruby | 3 | 4.505 | 4.414 | 4.961 | 0.293 | 4.627 | 4.659 | 42.7 | 0.21× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.569 | 0.508 | 0.596 | 0.035 | 0.559 | 0.556 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.552 | 0.529 | 0.569 | 0.018 | 0.550 | 0.541 | 141.7 | 1.03× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.551 | 0.522 | 0.582 | 0.030 | 0.552 | 0.541 | 141.8 | 1.00× |
| lazy-ruby | 3 | 4.368 | 4.080 | 4.408 | 0.179 | 4.285 | 4.533 | 127.4 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.780 | 0.740 | 0.966 | 0.090 | 0.811 | 0.765 | 83.2 | 1.00× |
| lazy-ruby | 5 | 0.774 | 0.722 | 0.989 | 0.107 | 0.826 | 0.756 | 82.9 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.790 | 0.781 | 0.835 | 0.029 | 0.802 | 0.782 | 83.3 | 1.00× |
| lazy-ruby | 3 | 4.518 | 4.203 | 4.862 | 0.330 | 4.528 | 4.682 | 46.9 | 0.17× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.108

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.233 | 0.231 | 0.240 | 0.004 | 0.234 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.232 | 0.231 | 0.240 | 0.004 | 0.233 | 0.234 | 68.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.231 | 0.238 | 0.004 | 0.234 | 0.234 | 68.2 | 1.00× |
| lazy-ruby | 3 | 0.797 | 0.795 | 0.802 | 0.004 | 0.798 | 0.844 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.460 | 0.454 | 0.468 | 0.005 | 0.460 | 0.453 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.457 | 0.455 | 0.471 | 0.006 | 0.460 | 0.453 | 68.3 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.468 | 0.455 | 0.478 | 0.012 | 0.467 | 0.469 | 68.2 | 1.00× |
| lazy-ruby | 3 | 1.026 | 1.017 | 1.031 | 0.007 | 1.025 | 1.062 | 58.8 | 0.46× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.281 | 0.277 | 0.282 | 0.002 | 0.280 | 0.297 | 109.2 | 1.00× |
| lazy-ruby | 5 | 0.285 | 0.279 | 0.287 | 0.003 | 0.284 | 0.281 | 109.3 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.282 | 0.280 | 0.282 | 0.001 | 0.281 | 0.266 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.844 | 0.836 | 0.844 | 0.005 | 0.842 | 0.891 | 100.6 | 0.33× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.502 | 0.492 | 0.504 | 0.005 | 0.499 | 0.500 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.497 | 0.495 | 0.511 | 0.007 | 0.501 | 0.516 | 108.9 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.497 | 0.496 | 0.509 | 0.007 | 0.500 | 0.500 | 109.1 | 1.00× |
| lazy-ruby | 3 | 1.065 | 1.063 | 1.070 | 0.004 | 1.066 | 1.094 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
