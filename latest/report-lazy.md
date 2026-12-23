# tebako benchmark report — runtime-lazy-vs-eager

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.170 | 0.166 | 0.170 | 0.002 | 0.169 | 0.168 | 70.5 | 1.00× |
| lazy-ruby | 5 | 0.170 | 0.164 | 0.170 | 0.002 | 0.168 | 0.168 | 70.5 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.168 | 0.168 | 0.170 | 0.001 | 0.169 | 0.167 | 70.5 | 1.00× |
| lazy-ruby | 3 | 2.087 | 2.044 | 2.110 | 0.033 | 2.080 | 2.193 | 48.5 | 0.08× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.335 | 0.333 | 0.338 | 0.002 | 0.336 | 0.334 | 70.6 | 1.00× |
| lazy-ruby | 5 | 0.338 | 0.335 | 0.344 | 0.003 | 0.338 | 0.336 | 70.6 | 0.99× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.337 | 0.333 | 0.348 | 0.007 | 0.339 | 0.337 | 70.6 | 1.00× |
| lazy-ruby | 3 | 2.197 | 2.191 | 2.215 | 0.013 | 2.201 | 2.324 | 48.7 | 0.15× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.186 | 0.186 | 0.189 | 0.001 | 0.187 | 0.186 | 180.3 | 1.00× |
| lazy-ruby | 5 | 0.187 | 0.187 | 0.189 | 0.001 | 0.187 | 0.186 | 180.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.189 | 0.188 | 0.190 | 0.001 | 0.189 | 0.187 | 180.1 | 1.00× |
| lazy-ruby | 3 | 2.087 | 2.069 | 2.106 | 0.019 | 2.087 | 2.176 | 157.6 | 0.09× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.306 | 0.306 | 0.309 | 0.001 | 0.307 | 0.306 | 102.0 | 1.00× |
| lazy-ruby | 5 | 0.307 | 0.306 | 0.308 | 0.001 | 0.307 | 0.306 | 102.1 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.306 | 0.306 | 0.306 | 0.000 | 0.306 | 0.305 | 102.2 | 1.00× |
| lazy-ruby | 3 | 2.242 | 2.203 | 2.246 | 0.024 | 2.231 | 2.333 | 62.1 | 0.14× |

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.229 | 0.227 | 0.235 | 0.003 | 0.230 | 0.228 | 79.6 | 1.00× |
| lazy-ruby | 5 | 0.230 | 0.227 | 0.233 | 0.003 | 0.229 | 0.229 | 75.8 | 0.99× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.233 | 0.233 | 0.233 | 0.000 | 0.233 | 0.231 | 79.9 | 1.00× |
| lazy-ruby | 3 | 5.562 | 5.447 | 5.580 | 0.072 | 5.530 | 5.611 | 47.8 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.396 | 0.392 | 0.400 | 0.003 | 0.395 | 0.395 | 80.0 | 1.00× |
| lazy-ruby | 5 | 0.395 | 0.393 | 0.397 | 0.002 | 0.395 | 0.393 | 79.9 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.395 | 0.394 | 0.398 | 0.002 | 0.396 | 0.394 | 79.9 | 1.00× |
| lazy-ruby | 3 | 5.556 | 5.517 | 5.729 | 0.113 | 5.600 | 5.605 | 51.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.266 | 0.264 | 0.268 | 0.001 | 0.266 | 0.265 | 188.5 | 1.00× |
| lazy-ruby | 5 | 0.266 | 0.264 | 0.268 | 0.002 | 0.265 | 0.264 | 188.7 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.263 | 0.259 | 0.264 | 0.002 | 0.262 | 0.262 | 188.5 | 1.00× |
| lazy-ruby | 3 | 5.459 | 5.324 | 5.575 | 0.125 | 5.453 | 5.540 | 157.5 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.396 | 0.393 | 0.400 | 0.002 | 0.396 | 0.394 | 112.0 | 1.00× |
| lazy-ruby | 5 | 0.398 | 0.396 | 0.402 | 0.002 | 0.398 | 0.397 | 112.4 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.399 | 0.394 | 0.399 | 0.003 | 0.397 | 0.398 | 111.9 | 1.00× |
| lazy-ruby | 3 | 5.530 | 5.415 | 5.530 | 0.066 | 5.492 | 5.578 | 64.8 | 0.07× |

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.232 | 0.239 | 0.003 | 0.236 | 0.234 | 72.2 | 1.00× |
| lazy-ruby | 5 | 0.236 | 0.234 | 0.236 | 0.001 | 0.236 | 0.234 | 72.3 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.234 | 0.234 | 0.234 | 0.000 | 0.234 | 0.233 | 72.2 | 1.00× |
| lazy-ruby | 3 | 2.239 | 2.234 | 2.307 | 0.041 | 2.260 | 2.353 | 47.3 | 0.10× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.438 | 0.438 | 0.451 | 0.005 | 0.441 | 0.437 | 72.4 | 1.00× |
| lazy-ruby | 5 | 0.440 | 0.438 | 0.440 | 0.001 | 0.439 | 0.439 | 72.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.438 | 0.438 | 0.442 | 0.003 | 0.439 | 0.438 | 72.3 | 1.00× |
| lazy-ruby | 3 | 2.447 | 2.445 | 2.453 | 0.004 | 2.448 | 2.559 | 47.3 | 0.18× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.259 | 0.255 | 0.263 | 0.003 | 0.258 | 0.257 | 182.3 | 1.00× |
| lazy-ruby | 5 | 0.259 | 0.255 | 0.259 | 0.002 | 0.258 | 0.257 | 182.3 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.255 | 0.255 | 0.255 | 0.000 | 0.255 | 0.254 | 182.4 | 1.00× |
| lazy-ruby | 3 | 2.281 | 2.257 | 2.286 | 0.015 | 2.275 | 2.394 | 156.1 | 0.11× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.424 | 0.421 | 0.426 | 0.002 | 0.423 | 0.422 | 101.7 | 1.00× |
| lazy-ruby | 5 | 0.421 | 0.419 | 0.423 | 0.002 | 0.421 | 0.421 | 101.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.424 | 0.422 | 0.426 | 0.002 | 0.424 | 0.421 | 101.8 | 1.00× |
| lazy-ruby | 3 | 2.422 | 2.421 | 2.423 | 0.001 | 2.422 | 2.534 | 62.6 | 0.17× |

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.326 | 0.326 | 0.335 | 0.004 | 0.329 | 0.325 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.324 | 0.322 | 0.334 | 0.005 | 0.326 | 0.323 | 75.0 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.330 | 0.322 | 0.341 | 0.009 | 0.331 | 0.329 | 75.3 | 1.00× |
| lazy-ruby | 3 | 7.576 | 7.486 | 7.579 | 0.053 | 7.547 | 7.579 | 49.6 | 0.04× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.536 | 0.534 | 0.544 | 0.005 | 0.538 | 0.535 | 75.1 | 1.00× |
| lazy-ruby | 5 | 0.538 | 0.536 | 0.544 | 0.003 | 0.539 | 0.537 | 75.0 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.542 | 0.538 | 0.544 | 0.003 | 0.541 | 0.540 | 75.2 | 1.00× |
| lazy-ruby | 3 | 7.744 | 7.726 | 7.771 | 0.022 | 7.747 | 7.746 | 49.5 | 0.07× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.371 | 0.368 | 0.376 | 0.003 | 0.371 | 0.369 | 185.5 | 1.00× |
| lazy-ruby | 5 | 0.370 | 0.366 | 0.370 | 0.002 | 0.369 | 0.368 | 185.8 | 1.00× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.366 | 0.363 | 0.368 | 0.003 | 0.365 | 0.364 | 185.6 | 1.00× |
| lazy-ruby | 3 | 7.586 | 7.483 | 7.655 | 0.086 | 7.575 | 7.650 | 156.1 | 0.05× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.577 | 0.574 | 0.580 | 0.002 | 0.577 | 0.575 | 105.3 | 1.00× |
| lazy-ruby | 5 | 0.578 | 0.575 | 0.584 | 0.004 | 0.580 | 0.576 | 105.3 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.578 | 0.575 | 0.580 | 0.002 | 0.578 | 0.576 | 105.2 | 1.00× |
| lazy-ruby | 3 | 7.727 | 7.714 | 7.807 | 0.050 | 7.749 | 7.730 | 62.5 | 0.07× |

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.216 | 0.209 | 0.225 | 0.006 | 0.216 | 0.197 | 62.2 | 1.00× |
| lazy-ruby | 5 | 0.213 | 0.207 | 0.229 | 0.010 | 0.216 | 0.203 | 62.1 | 1.01× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.208 | 0.204 | 0.218 | 0.007 | 0.210 | 0.194 | 61.3 | 1.00× |
| lazy-ruby | 3 | 0.994 | 0.968 | 1.076 | 0.056 | 1.013 | 1.043 | 56.1 | 0.21× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.443 | 0.427 | 0.497 | 0.028 | 0.453 | 0.421 | 63.2 | 1.00× |
| lazy-ruby | 5 | 0.431 | 0.424 | 0.529 | 0.046 | 0.457 | 0.423 | 62.9 | 1.03× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.426 | 0.404 | 0.429 | 0.014 | 0.420 | 0.404 | 62.5 | 1.00× |
| lazy-ruby | 3 | 1.126 | 1.102 | 1.153 | 0.025 | 1.127 | 1.193 | 52.2 | 0.38× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.236 | 0.228 | 0.245 | 0.007 | 0.236 | 0.214 | 162.6 | 1.00× |
| lazy-ruby | 5 | 0.240 | 0.234 | 0.306 | 0.031 | 0.252 | 0.217 | 165.3 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.230 | 0.227 | 0.245 | 0.010 | 0.234 | 0.216 | 164.1 | 1.00× |
| lazy-ruby | 3 | 1.046 | 0.962 | 1.178 | 0.109 | 1.062 | 1.146 | 146.0 | 0.22× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.423 | 0.402 | 0.474 | 0.029 | 0.429 | 0.402 | 92.8 | 1.00× |
| lazy-ruby | 5 | 0.426 | 0.407 | 0.460 | 0.023 | 0.433 | 0.406 | 94.5 | 0.99× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.413 | 0.405 | 0.416 | 0.006 | 0.411 | 0.397 | 90.9 | 1.00× |
| lazy-ruby | 3 | 1.292 | 1.132 | 1.415 | 0.142 | 1.280 | 1.329 | 65.2 | 0.32× |

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.360 | 0.338 | 0.486 | 0.060 | 0.380 | 0.345 | 57.4 | 1.00× |
| lazy-ruby | 5 | 0.360 | 0.324 | 0.460 | 0.052 | 0.371 | 0.347 | 57.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.331 | 0.318 | 0.341 | 0.012 | 0.330 | 0.315 | 57.6 | 1.00× |
| lazy-ruby | 3 | 3.099 | 3.081 | 3.636 | 0.315 | 3.272 | 3.201 | 43.0 | 0.11× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.832 | 0.703 | 0.895 | 0.071 | 0.812 | 0.822 | 57.2 | 1.00× |
| lazy-ruby | 5 | 0.832 | 0.821 | 0.851 | 0.012 | 0.835 | 0.823 | 57.4 | 1.00× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.934 | 0.862 | 0.977 | 0.058 | 0.924 | 0.921 | 57.3 | 1.00× |
| lazy-ruby | 3 | 4.404 | 4.234 | 4.527 | 0.147 | 4.389 | 4.534 | 42.7 | 0.21× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.493 | 0.461 | 0.538 | 0.032 | 0.491 | 0.480 | 141.6 | 1.00× |
| lazy-ruby | 5 | 0.505 | 0.477 | 0.529 | 0.018 | 0.503 | 0.492 | 141.7 | 0.98× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.516 | 0.504 | 0.552 | 0.025 | 0.524 | 0.503 | 141.9 | 1.00× |
| lazy-ruby | 3 | 4.104 | 3.849 | 4.171 | 0.170 | 4.041 | 4.235 | 126.9 | 0.13× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.828 | 0.758 | 1.197 | 0.179 | 0.882 | 0.819 | 83.2 | 1.00× |
| lazy-ruby | 5 | 0.843 | 0.726 | 0.995 | 0.105 | 0.832 | 0.828 | 83.0 | 0.98× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.769 | 0.746 | 0.792 | 0.023 | 0.769 | 0.760 | 83.1 | 1.00× |
| lazy-ruby | 3 | 4.027 | 3.908 | 4.241 | 0.169 | 4.059 | 4.150 | 46.9 | 0.19× |

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.109

### boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.173 | 0.171 | 0.182 | 0.005 | 0.174 | 0.172 | 68.3 | 1.00× |
| lazy-ruby | 5 | 0.174 | 0.170 | 0.179 | 0.003 | 0.174 | 0.172 | 68.2 | 1.00× |

### boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.175 | 0.175 | 0.185 | 0.006 | 0.178 | 0.188 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.562 | 0.560 | 0.597 | 0.021 | 0.573 | 0.594 | 58.7 | 0.31× |

### fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.278 | 0.269 | 0.284 | 0.006 | 0.277 | 0.281 | 68.1 | 1.00× |
| lazy-ruby | 5 | 0.285 | 0.283 | 0.291 | 0.003 | 0.286 | 0.281 | 68.0 | 0.97× |

### fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.274 | 0.274 | 0.275 | 0.001 | 0.274 | 0.266 | 68.4 | 1.00× |
| lazy-ruby | 3 | 0.678 | 0.676 | 0.691 | 0.008 | 0.681 | 0.688 | 58.7 | 0.40× |

### ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.207 | 0.206 | 0.212 | 0.002 | 0.208 | 0.219 | 109.3 | 1.00× |
| lazy-ruby | 5 | 0.209 | 0.208 | 0.211 | 0.001 | 0.209 | 0.203 | 109.2 | 0.99× |

### ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.212 | 0.212 | 0.213 | 0.001 | 0.212 | 0.203 | 109.7 | 1.00× |
| lazy-ruby | 3 | 0.589 | 0.587 | 0.601 | 0.007 | 0.592 | 0.609 | 100.6 | 0.36× |

### treewalk — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 5 | 0.351 | 0.348 | 0.356 | 0.004 | 0.352 | 0.344 | 108.9 | 1.00× |
| lazy-ruby | 5 | 0.352 | 0.346 | 0.362 | 0.007 | 0.354 | 0.359 | 108.8 | 1.00× |

### treewalk — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs eager-ruby |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| eager-ruby | 3 | 0.347 | 0.345 | 0.360 | 0.008 | 0.350 | 0.344 | 109.1 | 1.00× |
| lazy-ruby | 3 | 0.739 | 0.736 | 0.741 | 0.003 | 0.738 | 0.734 | 82.9 | 0.47× |

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
