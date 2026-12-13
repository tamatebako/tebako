# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.162 | 0.159 | 0.164 | 0.001 | 0.162 | 0.160 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.162 | 0.159 | 0.162 | 0.001 | 0.161 | 0.160 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.162 | 0.161 | 0.162 | 0.000 | 0.162 | 0.160 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.102 | 2.101 | 2.105 | 0.002 | 2.103 | 2.192 | 48.3 | 0.08× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.329 | 0.325 | 0.329 | 0.002 | 0.328 | 0.327 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.327 | 0.327 | 0.329 | 0.001 | 0.328 | 0.327 | 70.6 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.329 | 0.327 | 0.329 | 0.001 | 0.328 | 0.328 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.269 | 2.230 | 2.271 | 0.023 | 2.256 | 2.359 | 48.5 | 0.14× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.178 | 0.178 | 0.178 | 0.000 | 0.178 | 0.177 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.178 | 0.178 | 0.178 | 0.000 | 0.178 | 0.177 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.178 | 0.178 | 0.178 | 0.000 | 0.178 | 0.177 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.078 | 2.076 | 2.118 | 0.023 | 2.091 | 2.167 | 156.6 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.298 | 0.298 | 0.298 | 0.000 | 0.298 | 0.297 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.298 | 0.296 | 0.298 | 0.001 | 0.297 | 0.297 | 102.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.296 | 0.296 | 0.298 | 0.001 | 0.297 | 0.295 | 102.1 | 1.00× |
| lazy-ruby | 3 | 2.196 | 2.196 | 2.201 | 0.003 | 2.198 | 2.289 | 62.4 | 0.13× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.186 | 0.182 | 0.189 | 0.002 | 0.186 | 0.184 | 79.9 | 1.00× |
| lazy-ruby | 5 | 0.184 | 0.182 | 0.187 | 0.002 | 0.185 | 0.183 | 79.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.185 | 0.183 | 0.185 | 0.001 | 0.184 | 0.183 | 79.9 | 1.00× |
| lazy-ruby | 3 | 4.487 | 4.460 | 4.487 | 0.016 | 4.478 | 4.507 | 51.3 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.338 | 0.338 | 0.340 | 0.001 | 0.339 | 0.337 | 79.8 | 1.00× |
| lazy-ruby | 5 | 0.337 | 0.335 | 0.341 | 0.002 | 0.338 | 0.336 | 79.8 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.337 | 0.336 | 0.338 | 0.001 | 0.337 | 0.336 | 79.7 | 1.00× |
| lazy-ruby | 3 | 4.631 | 4.614 | 4.655 | 0.021 | 4.633 | 4.660 | 51.6 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.215 | 0.214 | 0.216 | 0.001 | 0.215 | 0.214 | 188.9 | 1.00× |
| lazy-ruby | 5 | 0.214 | 0.214 | 0.214 | 0.000 | 0.214 | 0.213 | 188.9 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.216 | 0.215 | 0.217 | 0.001 | 0.216 | 0.215 | 188.7 | 1.00× |
| lazy-ruby | 3 | 4.483 | 4.459 | 4.517 | 0.029 | 4.486 | 4.510 | 157.4 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.317 | 0.313 | 0.318 | 0.002 | 0.316 | 0.316 | 112.1 | 1.00× |
| lazy-ruby | 5 | 0.317 | 0.315 | 0.320 | 0.002 | 0.317 | 0.316 | 111.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.316 | 0.314 | 0.317 | 0.002 | 0.316 | 0.314 | 111.8 | 1.00× |
| lazy-ruby | 3 | 4.591 | 4.588 | 4.620 | 0.018 | 4.600 | 4.642 | 64.8 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261207.207.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.170 | 0.170 | 0.170 | 0.000 | 0.170 | 0.169 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.170 | 0.170 | 0.172 | 0.001 | 0.170 | 0.169 | 72.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.172 | 0.172 | 0.172 | 0.000 | 0.172 | 0.170 | 72.3 | 1.00× |
| lazy-ruby | 3 | 1.973 | 1.945 | 1.974 | 0.016 | 1.964 | 2.031 | 47.2 | 0.09× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.348 | 0.352 | 0.001 | 0.350 | 0.349 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.350 | 0.348 | 0.350 | 0.001 | 0.349 | 0.349 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.348 | 0.348 | 0.350 | 0.001 | 0.348 | 0.348 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.157 | 2.128 | 2.161 | 0.018 | 2.149 | 2.240 | 47.2 | 0.16× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.189 | 0.187 | 0.209 | 0.009 | 0.193 | 0.187 | 182.5 | 1.00× |
| lazy-ruby | 5 | 0.189 | 0.188 | 0.191 | 0.001 | 0.189 | 0.188 | 182.5 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.188 | 0.189 | 0.000 | 0.189 | 0.188 | 182.4 | 1.00× |
| lazy-ruby | 3 | 1.985 | 1.930 | 2.021 | 0.046 | 1.978 | 2.046 | 156.3 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.311 | 0.311 | 0.313 | 0.001 | 0.311 | 0.310 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.313 | 0.308 | 0.313 | 0.002 | 0.311 | 0.311 | 101.7 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.311 | 0.311 | 0.311 | 0.000 | 0.311 | 0.310 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.088 | 2.055 | 2.148 | 0.047 | 2.097 | 2.202 | 62.7 | 0.15× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.337 | 0.323 | 0.349 | 0.011 | 0.337 | 0.335 | 75.2 | 1.00× |
| lazy-ruby | 5 | 0.332 | 0.325 | 0.339 | 0.006 | 0.333 | 0.331 | 75.2 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.330 | 0.329 | 0.332 | 0.002 | 0.331 | 0.329 | 75.0 | 1.00× |
| lazy-ruby | 3 | 7.540 | 7.479 | 7.543 | 0.036 | 7.520 | 7.532 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.559 | 0.554 | 0.579 | 0.010 | 0.564 | 0.558 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.564 | 0.562 | 0.566 | 0.002 | 0.564 | 0.562 | 75.1 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.557 | 0.557 | 0.558 | 0.001 | 0.557 | 0.556 | 75.3 | 1.00× |
| lazy-ruby | 3 | 7.779 | 7.766 | 7.789 | 0.011 | 7.778 | 7.775 | 49.4 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.366 | 0.363 | 0.372 | 0.003 | 0.367 | 0.365 | 185.7 | 1.00× |
| lazy-ruby | 5 | 0.366 | 0.359 | 0.369 | 0.004 | 0.365 | 0.365 | 185.6 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.363 | 0.361 | 0.375 | 0.008 | 0.367 | 0.363 | 185.4 | 1.00× |
| lazy-ruby | 3 | 7.566 | 7.537 | 7.629 | 0.047 | 7.577 | 7.585 | 155.6 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.587 | 0.578 | 0.596 | 0.007 | 0.588 | 0.584 | 105.4 | 1.00× |
| lazy-ruby | 5 | 0.578 | 0.573 | 0.587 | 0.006 | 0.580 | 0.577 | 105.2 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.602 | 0.587 | 0.605 | 0.010 | 0.598 | 0.600 | 105.3 | 1.00× |
| lazy-ruby | 3 | 7.768 | 7.767 | 7.787 | 0.011 | 7.774 | 7.764 | 63.0 | 0.08× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261207.0585.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.223 | 0.205 | 0.224 | 0.009 | 0.217 | 0.202 | 62.2 | 1.00× |
| lazy-ruby | 5 | 0.222 | 0.195 | 0.238 | 0.017 | 0.220 | 0.210 | 61.5 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.214 | 0.206 | 0.217 | 0.006 | 0.212 | 0.199 | 63.2 | 1.00× |
| lazy-ruby | 3 | 0.897 | 0.893 | 0.944 | 0.028 | 0.911 | 0.970 | 52.8 | 0.24× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.418 | 0.415 | 0.435 | 0.009 | 0.422 | 0.395 | 61.8 | 1.00× |
| lazy-ruby | 5 | 0.415 | 0.405 | 0.436 | 0.013 | 0.417 | 0.393 | 62.9 | 1.01× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.406 | 0.400 | 0.424 | 0.012 | 0.410 | 0.388 | 61.4 | 1.00× |
| lazy-ruby | 3 | 1.076 | 1.057 | 1.105 | 0.024 | 1.080 | 1.160 | 52.5 | 0.38× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.211 | 0.193 | 0.214 | 0.009 | 0.207 | 0.191 | 164.1 | 1.00× |
| lazy-ruby | 5 | 0.207 | 0.200 | 0.216 | 0.006 | 0.208 | 0.190 | 163.5 | 1.02× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.207 | 0.205 | 0.223 | 0.010 | 0.212 | 0.198 | 162.9 | 1.00× |
| lazy-ruby | 3 | 0.853 | 0.851 | 0.884 | 0.019 | 0.863 | 0.923 | 149.6 | 0.24× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.395 | 0.377 | 0.413 | 0.014 | 0.396 | 0.381 | 90.7 | 1.00× |
| lazy-ruby | 5 | 0.405 | 0.363 | 0.422 | 0.023 | 0.400 | 0.384 | 92.1 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.406 | 0.405 | 0.420 | 0.008 | 0.410 | 0.383 | 97.6 | 1.00× |
| lazy-ruby | 3 | 1.078 | 1.047 | 1.085 | 0.020 | 1.070 | 1.127 | 67.3 | 0.38× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261207.0896.2
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.386 | 0.369 | 0.410 | 0.018 | 0.387 | 0.379 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.398 | 0.354 | 0.420 | 0.026 | 0.394 | 0.389 | 57.0 | 0.97× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.436 | 0.430 | 0.483 | 0.029 | 0.450 | 0.430 | 57.3 | 1.00× |
| lazy-ruby | 3 | 3.195 | 3.135 | 3.543 | 0.220 | 3.291 | 3.305 | 42.9 | 0.14× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.853 | 0.813 | 0.907 | 0.041 | 0.858 | 0.838 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.807 | 0.786 | 0.914 | 0.052 | 0.830 | 0.791 | 57.1 | 1.06× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.930 | 0.883 | 0.970 | 0.044 | 0.928 | 0.920 | 57.2 | 1.00× |
| lazy-ruby | 3 | 3.748 | 3.660 | 4.300 | 0.347 | 3.903 | 3.854 | 42.8 | 0.25× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.476 | 0.413 | 0.795 | 0.171 | 0.560 | 0.461 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.571 | 0.447 | 0.790 | 0.165 | 0.606 | 0.565 | 141.7 | 0.83× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.483 | 0.414 | 0.522 | 0.055 | 0.473 | 0.468 | 141.7 | 1.00× |
| lazy-ruby | 3 | 3.853 | 3.636 | 3.905 | 0.143 | 3.798 | 3.984 | 127.3 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.962 | 0.878 | 1.070 | 0.080 | 0.963 | 0.947 | 83.2 | 1.00× |
| lazy-ruby | 5 | 0.984 | 0.873 | 1.081 | 0.079 | 0.969 | 0.973 | 82.7 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.966 | 0.963 | 0.992 | 0.016 | 0.973 | 0.952 | 83.0 | 1.00× |
| lazy-ruby | 3 | 4.269 | 4.208 | 5.047 | 0.468 | 4.508 | 4.415 | 46.7 | 0.23× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261207.335.1
Versions: tebako 2.8.102

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.232 | 0.231 | 0.237 | 0.002 | 0.233 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.233 | 0.231 | 0.245 | 0.006 | 0.235 | 0.219 | 68.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.235 | 0.233 | 0.238 | 0.002 | 0.235 | 0.234 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.801 | 0.798 | 0.807 | 0.005 | 0.802 | 0.828 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.456 | 0.451 | 0.547 | 0.041 | 0.474 | 0.453 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.458 | 0.452 | 0.479 | 0.011 | 0.461 | 0.453 | 68.3 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.454 | 0.451 | 0.456 | 0.003 | 0.454 | 0.453 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.023 | 1.017 | 1.032 | 0.008 | 1.024 | 1.047 | 58.8 | 0.44× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.289 | 0.281 | 0.292 | 0.004 | 0.288 | 0.297 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.281 | 0.279 | 0.282 | 0.001 | 0.281 | 0.281 | 108.8 | 1.03× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.285 | 0.284 | 0.299 | 0.008 | 0.289 | 0.297 | 109.5 | 1.00× |
| lazy-ruby | 3 | 0.844 | 0.843 | 0.853 | 0.005 | 0.847 | 0.891 | 100.4 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.503 | 0.501 | 0.509 | 0.003 | 0.504 | 0.500 | 108.8 | 1.00× |
| lazy-ruby | 5 | 0.501 | 0.499 | 0.506 | 0.003 | 0.502 | 0.516 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.501 | 0.500 | 0.502 | 0.001 | 0.501 | 0.484 | 109.2 | 1.00× |
| lazy-ruby | 3 | 1.068 | 1.062 | 1.068 | 0.003 | 1.066 | 1.094 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
