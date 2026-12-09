# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.168 | 0.168 | 0.168 | 0.000 | 0.168 | 0.167 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.168 | 0.168 | 0.170 | 0.001 | 0.168 | 0.166 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.168 | 0.168 | 0.168 | 0.000 | 0.168 | 0.166 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.021 | 2.019 | 2.063 | 0.025 | 2.034 | 2.151 | 49.3 | 0.08× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.333 | 0.331 | 0.336 | 0.002 | 0.334 | 0.333 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.333 | 0.333 | 0.335 | 0.001 | 0.334 | 0.333 | 70.6 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.335 | 0.333 | 0.341 | 0.004 | 0.337 | 0.334 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.271 | 2.188 | 2.271 | 0.048 | 2.244 | 2.360 | 48.5 | 0.15× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.184 | 0.184 | 0.186 | 0.001 | 0.185 | 0.184 | 180.2 | 1.00× |
| lazy-ruby | 5 | 0.186 | 0.184 | 0.187 | 0.001 | 0.186 | 0.185 | 180.2 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.186 | 0.184 | 0.186 | 0.001 | 0.186 | 0.185 | 180.2 | 1.00× |
| lazy-ruby | 3 | 2.077 | 2.033 | 2.121 | 0.044 | 2.077 | 2.167 | 156.7 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.304 | 0.306 | 0.001 | 0.306 | 0.304 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.304 | 0.304 | 0.307 | 0.001 | 0.305 | 0.304 | 102.0 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.306 | 0.306 | 0.365 | 0.034 | 0.326 | 0.306 | 102.0 | 1.00× |
| lazy-ruby | 3 | 2.199 | 2.197 | 2.205 | 0.004 | 2.200 | 2.329 | 62.1 | 0.14× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15982.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.239 | 0.236 | 0.239 | 0.001 | 0.238 | 0.238 | 79.7 | 1.00× |
| lazy-ruby | 5 | 0.238 | 0.234 | 0.239 | 0.002 | 0.237 | 0.237 | 79.8 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.239 | 0.238 | 0.244 | 0.003 | 0.240 | 0.238 | 79.7 | 1.00× |
| lazy-ruby | 3 | 5.729 | 5.674 | 5.741 | 0.036 | 5.715 | 5.757 | 51.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.422 | 0.420 | 0.429 | 0.004 | 0.424 | 0.421 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.425 | 0.422 | 0.435 | 0.005 | 0.426 | 0.423 | 79.8 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.425 | 0.424 | 0.425 | 0.000 | 0.425 | 0.423 | 79.9 | 1.00× |
| lazy-ruby | 3 | 5.869 | 5.867 | 5.905 | 0.022 | 5.880 | 5.923 | 51.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.278 | 0.276 | 0.278 | 0.001 | 0.278 | 0.277 | 188.8 | 1.00× |
| lazy-ruby | 5 | 0.276 | 0.276 | 0.278 | 0.001 | 0.277 | 0.276 | 188.9 | 1.01× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.278 | 0.274 | 0.279 | 0.003 | 0.277 | 0.278 | 188.6 | 1.00× |
| lazy-ruby | 3 | 5.721 | 5.721 | 5.751 | 0.017 | 5.731 | 5.751 | 157.7 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.416 | 0.414 | 0.416 | 0.001 | 0.416 | 0.415 | 111.8 | 1.00× |
| lazy-ruby | 5 | 0.416 | 0.414 | 0.419 | 0.002 | 0.416 | 0.415 | 111.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.416 | 0.416 | 0.418 | 0.001 | 0.417 | 0.416 | 112.0 | 1.00× |
| lazy-ruby | 3 | 5.862 | 5.845 | 5.887 | 0.021 | 5.865 | 5.915 | 64.8 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.170 | 0.170 | 0.172 | 0.001 | 0.171 | 0.169 | 72.3 | 1.00× |
| lazy-ruby | 5 | 0.170 | 0.166 | 0.172 | 0.002 | 0.170 | 0.168 | 72.4 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.172 | 0.170 | 0.172 | 0.001 | 0.171 | 0.170 | 72.3 | 1.00× |
| lazy-ruby | 3 | 1.965 | 1.943 | 2.000 | 0.029 | 1.969 | 2.057 | 47.3 | 0.09× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.350 | 0.348 | 0.352 | 0.002 | 0.350 | 0.348 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.350 | 0.348 | 0.352 | 0.002 | 0.350 | 0.348 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.350 | 0.350 | 0.350 | 0.000 | 0.350 | 0.349 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.148 | 2.094 | 2.189 | 0.048 | 2.144 | 2.208 | 47.2 | 0.16× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.187 | 0.186 | 0.189 | 0.001 | 0.187 | 0.186 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.189 | 0.186 | 0.191 | 0.002 | 0.188 | 0.187 | 182.5 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.189 | 0.191 | 0.001 | 0.189 | 0.188 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.017 | 1.955 | 2.021 | 0.037 | 1.998 | 2.077 | 155.7 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.309 | 0.306 | 0.310 | 0.001 | 0.309 | 0.307 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.308 | 0.306 | 0.311 | 0.002 | 0.308 | 0.307 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.309 | 0.308 | 0.309 | 0.000 | 0.309 | 0.307 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.104 | 2.102 | 2.131 | 0.016 | 2.112 | 2.167 | 62.8 | 0.15× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.252 | 0.251 | 0.252 | 0.000 | 0.252 | 0.251 | 75.0 | 1.00× |
| lazy-ruby | 5 | 0.251 | 0.249 | 0.252 | 0.001 | 0.251 | 0.249 | 75.1 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.253 | 0.251 | 0.254 | 0.001 | 0.253 | 0.251 | 75.1 | 1.00× |
| lazy-ruby | 3 | 5.882 | 5.855 | 5.907 | 0.026 | 5.882 | 5.884 | 49.7 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.416 | 0.414 | 0.421 | 0.003 | 0.417 | 0.416 | 75.3 | 1.00× |
| lazy-ruby | 5 | 0.418 | 0.416 | 0.419 | 0.001 | 0.418 | 0.417 | 75.2 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.420 | 0.420 | 0.426 | 0.004 | 0.422 | 0.420 | 75.4 | 1.00× |
| lazy-ruby | 3 | 6.111 | 5.948 | 6.132 | 0.101 | 6.064 | 6.113 | 49.8 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.285 | 0.283 | 0.287 | 0.001 | 0.285 | 0.283 | 185.8 | 1.00× |
| lazy-ruby | 5 | 0.285 | 0.284 | 0.289 | 0.002 | 0.285 | 0.284 | 185.4 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.284 | 0.280 | 0.287 | 0.003 | 0.283 | 0.283 | 185.2 | 1.00× |
| lazy-ruby | 3 | 5.882 | 5.774 | 5.927 | 0.079 | 5.861 | 5.885 | 156.1 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.445 | 0.443 | 0.446 | 0.001 | 0.445 | 0.443 | 105.2 | 1.00× |
| lazy-ruby | 5 | 0.443 | 0.439 | 0.447 | 0.003 | 0.443 | 0.442 | 105.3 | 1.01× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.445 | 0.443 | 0.452 | 0.005 | 0.447 | 0.444 | 105.5 | 1.00× |
| lazy-ruby | 3 | 6.137 | 6.097 | 6.178 | 0.041 | 6.137 | 6.138 | 63.0 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.263 | 0.228 | 0.329 | 0.040 | 0.265 | 0.243 | 62.8 | 1.00× |
| lazy-ruby | 5 | 0.242 | 0.219 | 0.255 | 0.016 | 0.237 | 0.221 | 63.3 | 1.09× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.240 | 0.218 | 0.243 | 0.014 | 0.234 | 0.220 | 61.5 | 1.00× |
| lazy-ruby | 3 | 0.990 | 0.974 | 1.075 | 0.054 | 1.013 | 1.072 | 52.8 | 0.24× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.480 | 0.430 | 0.545 | 0.042 | 0.485 | 0.458 | 61.8 | 1.00× |
| lazy-ruby | 5 | 0.491 | 0.477 | 0.519 | 0.015 | 0.494 | 0.477 | 61.5 | 0.98× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.472 | 0.461 | 0.475 | 0.007 | 0.469 | 0.451 | 63.2 | 1.00× |
| lazy-ruby | 3 | 1.161 | 1.121 | 1.228 | 0.054 | 1.170 | 1.236 | 48.8 | 0.41× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.242 | 0.284 | 0.018 | 0.264 | 0.245 | 163.9 | 1.00× |
| lazy-ruby | 5 | 0.279 | 0.261 | 0.306 | 0.016 | 0.280 | 0.257 | 165.2 | 0.93× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.245 | 0.241 | 0.246 | 0.003 | 0.244 | 0.225 | 164.1 | 1.00× |
| lazy-ruby | 3 | 0.934 | 0.879 | 0.966 | 0.044 | 0.927 | 1.010 | 150.9 | 0.26× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.466 | 0.426 | 0.489 | 0.027 | 0.456 | 0.446 | 90.6 | 1.00× |
| lazy-ruby | 5 | 0.491 | 0.411 | 0.608 | 0.080 | 0.487 | 0.464 | 92.4 | 0.95× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.453 | 0.437 | 0.518 | 0.043 | 0.469 | 0.435 | 91.2 | 1.00× |
| lazy-ruby | 3 | 1.157 | 1.139 | 1.167 | 0.014 | 1.155 | 1.227 | 63.9 | 0.39× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.324 | 0.314 | 0.337 | 0.009 | 0.324 | 0.313 | 57.1 | 1.00× |
| lazy-ruby | 5 | 0.323 | 0.315 | 0.332 | 0.007 | 0.323 | 0.312 | 57.4 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.321 | 0.317 | 0.366 | 0.027 | 0.335 | 0.311 | 57.2 | 1.00× |
| lazy-ruby | 3 | 2.937 | 2.912 | 3.123 | 0.115 | 2.991 | 3.016 | 43.1 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.658 | 0.649 | 1.253 | 0.264 | 0.782 | 0.651 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.660 | 0.649 | 0.721 | 0.029 | 0.672 | 0.651 | 57.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.663 | 0.651 | 0.687 | 0.018 | 0.667 | 0.651 | 57.1 | 1.00× |
| lazy-ruby | 3 | 3.303 | 3.257 | 3.341 | 0.043 | 3.300 | 3.402 | 42.9 | 0.20× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.369 | 0.364 | 0.377 | 0.005 | 0.370 | 0.362 | 141.7 | 1.00× |
| lazy-ruby | 5 | 0.372 | 0.369 | 0.400 | 0.015 | 0.381 | 0.359 | 141.7 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.374 | 0.372 | 0.378 | 0.003 | 0.375 | 0.358 | 141.7 | 1.00× |
| lazy-ruby | 3 | 2.954 | 2.895 | 2.956 | 0.035 | 2.935 | 3.055 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.598 | 0.588 | 0.606 | 0.008 | 0.597 | 0.588 | 82.9 | 1.00× |
| lazy-ruby | 5 | 0.598 | 0.589 | 0.609 | 0.008 | 0.599 | 0.590 | 82.9 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.615 | 0.599 | 0.617 | 0.010 | 0.610 | 0.604 | 82.9 | 1.00× |
| lazy-ruby | 3 | 3.223 | 3.167 | 3.249 | 0.042 | 3.213 | 3.307 | 47.1 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.96

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.238 | 0.236 | 0.241 | 0.002 | 0.238 | 0.234 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.239 | 0.238 | 0.241 | 0.001 | 0.239 | 0.234 | 68.2 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.240 | 0.239 | 0.242 | 0.001 | 0.240 | 0.234 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.824 | 0.811 | 0.828 | 0.009 | 0.821 | 0.844 | 58.8 | 0.29× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.471 | 0.461 | 0.476 | 0.006 | 0.470 | 0.469 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.462 | 0.458 | 0.468 | 0.004 | 0.463 | 0.453 | 68.3 | 1.02× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.463 | 0.463 | 0.470 | 0.004 | 0.465 | 0.469 | 68.5 | 1.00× |
| lazy-ruby | 3 | 1.035 | 1.034 | 1.039 | 0.002 | 1.036 | 1.047 | 58.7 | 0.45× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.290 | 0.287 | 0.291 | 0.002 | 0.289 | 0.297 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.294 | 0.290 | 0.297 | 0.003 | 0.294 | 0.297 | 109.3 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.295 | 0.291 | 0.295 | 0.002 | 0.294 | 0.297 | 109.0 | 1.00× |
| lazy-ruby | 3 | 0.864 | 0.859 | 0.869 | 0.005 | 0.864 | 0.891 | 100.1 | 0.34× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.509 | 0.507 | 0.514 | 0.004 | 0.510 | 0.500 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.509 | 0.505 | 0.516 | 0.004 | 0.510 | 0.500 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.510 | 0.506 | 0.516 | 0.005 | 0.511 | 0.516 | 109.2 | 1.00× |
| lazy-ruby | 3 | 1.089 | 1.078 | 1.090 | 0.007 | 1.086 | 1.109 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15982.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
