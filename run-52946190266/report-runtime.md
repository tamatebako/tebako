# tebako benchmark report — runtime-on-system-vs-tebako

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.031 | 0.030 | 0.035 | 0.002 | 0.032 | 0.032 | 35.5 | 1.00× |
| tebako-java | 5 | 0.750 | 0.744 | 0.765 | 0.008 | 0.753 | 0.751 | 173.2 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.757 | 0.752 | 0.762 | 0.007 | 0.757 | 0.757 | 173.2 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.564 | 7.558 | 7.566 | 0.003 | 7.563 | 7.567 | 37.2 | 1.00× |
| tebako-java | 5 | 8.281 | 8.275 | 8.286 | 0.004 | 8.281 | 8.286 | 173.2 | 0.91× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.288 | 8.286 | 8.290 | 0.003 | 8.288 | 8.293 | 173.2 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.735 | 0.697 | 0.764 | 0.024 | 0.731 | 0.792 | 44.8 | 1.00× |
| tebako-java | 5 | 1.368 | 1.353 | 1.390 | 0.014 | 1.369 | 1.418 | 201.0 | 0.54× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.379 | 1.359 | 1.399 | 0.028 | 1.379 | 1.428 | 200.9 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.213 | 0.184 | 0.215 | 0.016 | 0.203 | 0.405 | 67.6 | 1.00× |
| tebako-java | 5 | 1.033 | 1.013 | 1.073 | 0.023 | 1.037 | 1.309 | 173.2 | 0.21× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.044 | 1.036 | 1.053 | 0.012 | 1.044 | 1.357 | 173.2 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.173 | 0.149 | 0.186 | 0.014 | 0.170 | 0.343 | 76.3 | 1.00× |
| tebako-java | 5 | 0.888 | 0.865 | 0.894 | 0.012 | 0.885 | 1.048 | 173.2 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.892 | 0.887 | 0.897 | 0.007 | 0.892 | 1.078 | 173.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.013 | 0.013 | 0.013 | 0.000 | 0.013 | 0.011 | 8.7 | 1.00× |
| tebako-python | 5 | 0.249 | 0.243 | 0.249 | 0.003 | 0.247 | 0.247 | 190.8 | 0.05× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.248 | 0.247 | 0.249 | 0.001 | 0.248 | 0.246 | 190.8 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 12.138 | 12.098 | 12.167 | 0.026 | 12.132 | 12.136 | 8.7 | 1.00× |
| tebako-python | 5 | 12.509 | 12.461 | 12.529 | 0.029 | 12.500 | 12.507 | 190.8 | 0.97× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 12.497 | 12.482 | 12.512 | 0.021 | 12.497 | 12.496 | 190.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.430 | 0.401 | 0.447 | 0.019 | 0.426 | 0.429 | 9.7 | 1.00× |
| tebako-python | 5 | 0.537 | 0.520 | 0.539 | 0.008 | 0.534 | 0.535 | 191.0 | 0.80× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.548 | 0.545 | 0.551 | 0.004 | 0.548 | 0.547 | 190.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.686 | 1.675 | 1.692 | 0.008 | 1.684 | 1.685 | 16.7 | 1.00× |
| tebako-python | 5 | 1.129 | 1.125 | 1.139 | 0.006 | 1.131 | 1.127 | 190.8 | 1.49× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.137 | 1.136 | 1.137 | 0.001 | 1.137 | 1.136 | 190.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.032 | 0.030 | 0.032 | 0.001 | 0.031 | 0.030 | 16.4 | 1.00× |
| tebako-python | 5 | 0.361 | 0.359 | 0.361 | 0.001 | 0.361 | 0.360 | 190.8 | 0.09× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.363 | 0.361 | 0.366 | 0.003 | 0.363 | 0.362 | 190.8 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.055 | 0.051 | 0.055 | 0.002 | 0.054 | 0.053 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.251 | 0.247 | 0.253 | 0.002 | 0.251 | 0.251 | 74.3 | 0.22× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.250 | 0.249 | 0.251 | 0.002 | 0.250 | 0.250 | 74.4 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.235 | 2.231 | 2.289 | 0.025 | 2.244 | 2.233 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.496 | 2.482 | 2.575 | 0.038 | 2.509 | 2.495 | 74.5 | 0.90× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.490 | 2.485 | 2.496 | 0.008 | 2.490 | 2.489 | 74.4 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.718 | 0.699 | 0.740 | 0.015 | 0.721 | 0.716 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.178 | 1.155 | 1.192 | 0.017 | 1.174 | 1.176 | 197.0 | 0.61× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.373 | 1.351 | 1.395 | 0.031 | 1.373 | 1.372 | 196.9 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.182 | 0.180 | 0.187 | 0.003 | 0.183 | 0.180 | 68.1 | — |
| tebako-ruby | 5 | 0.583 | 0.577 | 0.610 | 0.013 | 0.587 | 0.578 | 74.6 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.179 | 0.178 | 0.180 | 0.001 | 0.179 | 0.178 | 68.1 | — |
| tebako-ruby | 2 | 0.576 | 0.574 | 0.578 | 0.003 | 0.576 | 0.575 | 74.3 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.105 | 0.103 | 0.109 | 0.003 | 0.105 | 0.103 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.157 | 1.154 | 1.169 | 0.007 | 1.160 | 1.156 | 77.3 | 0.09× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.162 | 1.161 | 1.163 | 0.001 | 1.162 | 1.161 | 77.4 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.090 | 0.088 | 0.090 | 0.001 | 0.089 | 0.088 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.274 | 0.270 | 0.274 | 0.002 | 0.273 | 0.272 | 78.3 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.267 | 0.266 | 0.268 | 0.001 | 0.267 | 0.266 | 78.1 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-fib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-stdlib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-ioread / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-statloop / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.036 | 0.034 | 0.039 | 0.002 | 0.036 | 0.037 | 37.1 | 1.00× |
| tebako-java | 5 | 1.058 | 1.046 | 1.061 | 0.007 | 1.054 | 1.054 | 181.8 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.059 | 1.050 | 1.068 | 0.013 | 1.059 | 1.063 | 182.1 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 11.832 | 11.790 | 11.846 | 0.023 | 11.824 | 11.840 | 39.0 | 1.00× |
| tebako-java | 5 | 12.839 | 12.735 | 12.928 | 0.071 | 12.841 | 12.851 | 182.2 | 0.92× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 12.810 | 12.798 | 12.821 | 0.016 | 12.810 | 12.819 | 182.0 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 3.529 | 3.525 | 3.606 | 0.036 | 3.551 | 3.607 | 47.6 | 1.00× |
| tebako-java | 5 | 1.699 | 1.681 | 1.745 | 0.028 | 1.712 | 1.839 | 208.0 | 2.08× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.714 | 1.711 | 1.716 | 0.004 | 1.714 | 1.810 | 207.7 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.288 | 0.270 | 0.302 | 0.012 | 0.288 | 0.575 | 68.9 | 1.00× |
| tebako-java | 5 | 1.383 | 1.364 | 1.407 | 0.017 | 1.381 | 1.717 | 182.1 | 0.21× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.383 | 1.369 | 1.398 | 0.021 | 1.383 | 1.746 | 182.3 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.217 | 0.212 | 0.245 | 0.013 | 0.222 | 0.503 | 81.5 | 1.00× |
| tebako-java | 5 | 1.221 | 1.203 | 1.252 | 0.019 | 1.226 | 1.492 | 182.1 | 0.18× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.246 | 1.241 | 1.250 | 0.006 | 1.246 | 1.554 | 182.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.015 | 0.013 | 0.015 | 0.001 | 0.014 | 0.013 | 9.5 | 1.00× |
| tebako-python | 5 | 0.478 | 0.447 | 0.487 | 0.018 | 0.469 | 0.477 | 207.2 | 0.03× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.475 | 0.451 | 0.498 | 0.033 | 0.475 | 0.474 | 206.0 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 13.272 | 13.133 | 13.563 | 0.198 | 13.348 | 13.271 | 9.5 | 1.00× |
| tebako-python | 5 | 13.556 | 12.971 | 13.685 | 0.278 | 13.441 | 13.553 | 207.2 | 0.98× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 13.408 | 13.126 | 13.690 | 0.399 | 13.408 | 13.405 | 207.0 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.544 | 0.530 | 0.554 | 0.010 | 0.541 | 0.543 | 10.5 | 1.00× |
| tebako-python | 5 | 0.835 | 0.819 | 0.851 | 0.012 | 0.834 | 0.834 | 207.6 | 0.65× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.842 | 0.841 | 0.843 | 0.001 | 0.842 | 0.842 | 207.5 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 2.835 | 2.770 | 2.878 | 0.047 | 2.830 | 2.833 | 17.4 | 1.00× |
| tebako-python | 5 | 1.513 | 1.463 | 1.524 | 0.029 | 1.496 | 1.513 | 207.1 | 1.87× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.486 | 1.475 | 1.497 | 0.015 | 1.486 | 1.484 | 207.1 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.034 | 0.034 | 0.036 | 0.001 | 0.035 | 0.034 | 17.4 | 1.00× |
| tebako-python | 5 | 0.612 | 0.590 | 0.641 | 0.019 | 0.612 | 0.612 | 206.9 | 0.06× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.611 | 0.596 | 0.626 | 0.021 | 0.611 | 0.610 | 207.1 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.070 | 0.070 | 0.070 | 0.000 | 0.070 | 0.069 | 28.0 | 1.00× |
| tebako-ruby | 5 | 0.307 | 0.300 | 0.310 | 0.004 | 0.307 | 0.306 | 82.5 | 0.23× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.305 | 0.305 | 0.305 | 0.000 | 0.305 | 0.303 | 80.8 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.885 | 2.853 | 2.938 | 0.035 | 2.888 | 2.882 | 28.2 | 1.00× |
| tebako-ruby | 5 | 2.795 | 2.764 | 2.829 | 0.024 | 2.797 | 2.794 | 82.6 | 1.03× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.792 | 2.765 | 2.818 | 0.037 | 2.792 | 2.791 | 82.3 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.849 | 0.835 | 0.914 | 0.037 | 0.871 | 0.849 | 94.0 | 1.00× |
| tebako-ruby | 5 | 2.749 | 1.595 | 2.826 | 0.530 | 2.541 | 2.747 | 205.2 | 0.31× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 3.159 | 2.807 | 3.512 | 0.499 | 3.159 | 3.158 | 204.8 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.309 | 0.307 | 0.322 | 0.006 | 0.312 | 0.308 | 75.0 | — |
| tebako-ruby | 5 | 0.666 | 0.659 | 0.670 | 0.004 | 0.665 | 0.666 | 82.4 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.309 | 0.307 | 0.312 | 0.004 | 0.309 | 0.306 | 75.1 | — |
| tebako-ruby | 2 | 0.665 | 0.662 | 0.669 | 0.005 | 0.665 | 0.665 | 82.6 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.154 | 0.153 | 0.156 | 0.001 | 0.154 | 0.153 | 30.7 | 1.00× |
| tebako-ruby | 5 | 1.102 | 1.090 | 1.124 | 0.012 | 1.105 | 1.102 | 85.2 | 0.14× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.103 | 1.098 | 1.107 | 0.006 | 1.103 | 1.101 | 85.7 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.107 | 0.103 | 0.109 | 0.002 | 0.107 | 0.105 | 34.4 | 1.00× |
| tebako-ruby | 5 | 0.327 | 0.325 | 0.332 | 0.003 | 0.327 | 0.326 | 87.2 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.329 | 0.328 | 0.331 | 0.002 | 0.329 | 0.328 | 85.1 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-fib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-stdlib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-ioread / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-statloop / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.032 | 0.030 | 0.037 | 0.003 | 0.033 | 0.030 | 35.6 | 1.00× |
| tebako-java | 5 | 0.923 | 0.918 | 0.926 | 0.003 | 0.922 | 0.922 | 174.7 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.953 | 0.946 | 0.960 | 0.010 | 0.953 | 0.954 | 174.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.551 | 7.547 | 7.557 | 0.004 | 7.551 | 7.556 | 37.2 | 1.00× |
| tebako-java | 5 | 8.463 | 8.457 | 8.466 | 0.003 | 8.462 | 8.468 | 174.7 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.464 | 8.464 | 8.465 | 0.001 | 8.464 | 8.470 | 174.7 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.696 | 0.682 | 0.709 | 0.012 | 0.696 | 0.754 | 44.9 | 1.00× |
| tebako-java | 5 | 1.563 | 1.551 | 1.588 | 0.016 | 1.565 | 1.633 | 204.3 | 0.45× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.567 | 1.551 | 1.584 | 0.024 | 1.567 | 1.628 | 204.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.203 | 0.185 | 0.223 | 0.018 | 0.203 | 0.417 | 66.1 | 1.00× |
| tebako-java | 5 | 1.229 | 1.226 | 1.236 | 0.005 | 1.230 | 1.544 | 174.7 | 0.17× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.257 | 1.249 | 1.265 | 0.011 | 1.257 | 1.581 | 174.7 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.163 | 0.147 | 0.167 | 0.008 | 0.161 | 0.352 | 78.7 | 1.00× |
| tebako-java | 5 | 1.080 | 1.066 | 1.104 | 0.016 | 1.082 | 1.289 | 174.7 | 0.15× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.099 | 1.094 | 1.104 | 0.007 | 1.099 | 1.298 | 174.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.051 | 0.050 | 0.053 | 0.001 | 0.051 | 0.050 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.255 | 0.249 | 0.255 | 0.003 | 0.253 | 0.253 | 76.1 | 0.20× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.252 | 0.249 | 0.255 | 0.004 | 0.252 | 0.250 | 76.2 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.234 | 2.231 | 2.244 | 0.007 | 2.237 | 2.233 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.572 | 2.562 | 2.654 | 0.039 | 2.585 | 2.572 | 76.2 | 0.87× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.586 | 2.579 | 2.593 | 0.010 | 2.586 | 2.584 | 76.1 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.574 | 0.570 | 0.584 | 0.006 | 0.577 | 0.572 | 78.5 | 1.00× |
| tebako-ruby | 5 | 1.610 | 1.076 | 1.685 | 0.256 | 1.529 | 1.610 | 199.6 | 0.36× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.621 | 1.619 | 1.624 | 0.003 | 1.621 | 1.621 | 199.6 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.194 | 0.192 | 0.194 | 0.001 | 0.194 | 0.193 | 69.7 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.202 | 0.192 | 0.211 | 0.014 | 0.202 | 0.194 | 69.8 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.101 | 0.098 | 0.101 | 0.001 | 0.100 | 0.099 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.230 | 1.226 | 1.230 | 0.002 | 1.229 | 1.228 | 79.0 | 0.08× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.231 | 1.230 | 1.232 | 0.001 | 1.231 | 1.229 | 79.1 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.086 | 0.084 | 0.086 | 0.001 | 0.085 | 0.084 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.272 | 0.271 | 0.274 | 0.001 | 0.272 | 0.271 | 81.5 | 0.32× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.269 | 0.269 | 0.269 | 0.000 | 0.269 | 0.269 | 81.3 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-boot / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-fib / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-fib / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-stdlib / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-stdlib / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-ioread / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-ioread / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-statloop / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-statloop / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

Failed runs:

- ruby-spawn / tebako-ruby [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## linux-musl-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.028 | 0.026 | 0.031 | 0.002 | 0.029 | 0.030 | 37.2 | 1.00× |
| tebako-java | 5 | 1.043 | 1.020 | 1.100 | 0.030 | 1.052 | 1.042 | 175.6 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.034 | 1.021 | 1.047 | 0.018 | 1.034 | 1.036 | 175.6 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 6.621 | 6.493 | 6.710 | 0.089 | 6.598 | 6.625 | 39.1 | 1.00× |
| tebako-java | 5 | 7.581 | 7.566 | 8.208 | 0.274 | 7.733 | 7.585 | 175.6 | 0.87× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 7.699 | 7.690 | 7.708 | 0.013 | 7.699 | 7.705 | 175.6 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.501 | 0.494 | 0.502 | 0.004 | 0.499 | 0.570 | 48.7 | 1.00× |
| tebako-java | 5 | 1.497 | 1.478 | 1.529 | 0.020 | 1.500 | 1.569 | 209.6 | 0.33× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.477 | 1.475 | 1.479 | 0.003 | 1.477 | 1.548 | 209.5 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.201 | 0.197 | 0.210 | 0.006 | 0.203 | 0.400 | 71.2 | 1.00× |
| tebako-java | 5 | 1.346 | 1.334 | 1.355 | 0.008 | 1.345 | 1.637 | 175.6 | 0.15× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.358 | 1.352 | 1.365 | 0.010 | 1.358 | 1.651 | 175.6 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.148 | 0.145 | 0.154 | 0.003 | 0.149 | 0.332 | 81.7 | 1.00× |
| tebako-java | 5 | 1.210 | 1.185 | 1.215 | 0.012 | 1.207 | 1.421 | 175.6 | 0.12× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.217 | 1.204 | 1.231 | 0.019 | 1.217 | 1.423 | 175.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.044 | 0.042 | 0.047 | 0.002 | 0.044 | 0.043 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.258 | 0.246 | 0.266 | 0.008 | 0.257 | 0.258 | 79.8 | 0.17× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.251 | 0.248 | 0.254 | 0.004 | 0.251 | 0.249 | 79.4 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.491 | 1.473 | 1.672 | 0.083 | 1.534 | 1.490 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.424 | 1.388 | 1.462 | 0.027 | 1.427 | 1.424 | 79.6 | 1.05× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.405 | 1.400 | 1.411 | 0.008 | 1.405 | 1.404 | 78.8 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.483 | 0.470 | 0.512 | 0.016 | 0.485 | 0.480 | 94.1 | 1.00× |
| tebako-ruby | 5 | 1.064 | 1.052 | 1.507 | 0.199 | 1.151 | 1.063 | 201.9 | 0.45× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.272 | 1.063 | 1.480 | 0.295 | 1.272 | 1.270 | 202.5 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.287 | 0.287 | 0.291 | 0.002 | 0.289 | 0.287 | 72.0 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.289 | 0.281 | 0.298 | 0.011 | 0.289 | 0.288 | 71.9 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.111 | 0.111 | 0.113 | 0.001 | 0.111 | 0.110 | 30.9 | 1.00× |
| tebako-ruby | 5 | 1.203 | 1.120 | 1.222 | 0.041 | 1.192 | 1.202 | 82.9 | 0.09× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.199 | 1.146 | 1.252 | 0.075 | 1.199 | 1.197 | 82.6 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.067 | 0.065 | 0.069 | 0.002 | 0.067 | 0.065 | 34.5 | 1.00× |
| tebako-ruby | 5 | 0.274 | 0.268 | 0.282 | 0.006 | 0.275 | 0.272 | 84.7 | 0.24× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.272 | 0.266 | 0.278 | 0.008 | 0.272 | 0.271 | 84.8 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-boot / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-fib / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-fib / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-stdlib / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-stdlib / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-ioread / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-ioread / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-statloop / on-system-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- python-statloop / tebako-python: unavailable — platforms.yaml declares this gap: the musl runtime exe dynamically links libintl.so.8 — no boot on a bare musl system (tebako-runtime-python#76)
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

Failed runs:

- ruby-spawn / tebako-ruby [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## macos-arm64

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261215.0602.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.044 | 0.031 | 0.081 | 0.019 | 0.051 | 0.035 | 34.0 | 1.00× |
| tebako-java | 5 | 1.223 | 1.208 | 1.270 | 0.024 | 1.232 | 1.058 | 190.5 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.125 | 1.020 | 1.231 | 0.149 | 1.125 | 0.980 | 190.5 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 9.545 | 9.410 | 9.646 | 0.093 | 9.532 | 9.483 | 35.0 | 1.00× |
| tebako-java | 5 | 10.735 | 10.431 | 11.200 | 0.336 | 10.772 | 10.600 | 191.7 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 11.475 | 11.255 | 11.694 | 0.310 | 11.475 | 11.293 | 191.5 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.008 | 0.906 | 1.169 | 0.101 | 1.010 | 1.003 | 44.4 | 1.00× |
| tebako-java | 5 | 1.792 | 1.625 | 1.955 | 0.118 | 1.795 | 1.646 | 266.0 | 0.56× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.517 | 1.489 | 1.546 | 0.040 | 1.517 | 1.416 | 266.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.262 | 0.259 | 0.312 | 0.028 | 0.281 | 0.382 | 62.4 | 1.00× |
| tebako-java | 5 | 1.316 | 1.239 | 1.451 | 0.087 | 1.323 | 1.320 | 214.9 | 0.20× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.151 | 1.136 | 1.165 | 0.020 | 1.151 | 1.214 | 216.0 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.271 | 0.213 | 0.312 | 0.043 | 0.258 | 0.373 | 74.0 | 1.00× |
| tebako-java | 5 | 1.433 | 1.367 | 1.495 | 0.053 | 1.430 | 1.429 | 230.6 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.536 | 1.452 | 1.620 | 0.119 | 1.536 | 1.577 | 230.0 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.036 | 0.018 | 0.049 | 0.012 | 0.033 | 0.017 | 11.5 | 1.00× |
| tebako-python | 5 | 0.400 | 0.360 | 0.460 | 0.037 | 0.404 | 0.353 | 134.8 | 0.09× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.465 | 0.459 | 0.471 | 0.009 | 0.465 | 0.432 | 134.5 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 10.108 | 9.488 | 13.291 | 1.514 | 10.649 | 10.057 | 11.4 | 1.00× |
| tebako-python | 5 | 15.090 | 13.774 | 15.647 | 0.854 | 14.852 | 15.041 | 134.4 | 0.67× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 13.936 | 13.839 | 14.034 | 0.138 | 13.936 | 13.894 | 133.9 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.669 | 0.630 | 0.704 | 0.032 | 0.668 | 0.650 | 13.5 | 1.00× |
| tebako-python | 5 | 0.603 | 0.601 | 0.720 | 0.052 | 0.627 | 0.585 | 202.2 | 1.11× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.661 | 0.652 | 0.669 | 0.012 | 0.661 | 0.642 | 202.1 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.853 | 1.766 | 1.875 | 0.044 | 1.842 | 1.846 | 20.4 | 1.00× |
| tebako-python | 5 | 1.156 | 1.068 | 1.212 | 0.056 | 1.145 | 1.132 | 142.1 | 1.60× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.165 | 1.165 | 1.166 | 0.001 | 1.165 | 1.144 | 142.9 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.046 | 0.035 | 0.064 | 0.011 | 0.047 | 0.038 | 18.1 | 1.00× |
| tebako-python | 5 | 0.487 | 0.440 | 0.533 | 0.038 | 0.486 | 0.462 | 143.0 | 0.09× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.545 | 0.544 | 0.545 | 0.000 | 0.545 | 0.528 | 147.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.070 | 0.055 | 0.079 | 0.010 | 0.067 | 0.051 | 12.7 | 1.00× |
| tebako-ruby | 5 | 0.301 | 0.274 | 0.319 | 0.019 | 0.298 | 0.290 | 65.1 | 0.23× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.319 | 0.318 | 0.319 | 0.001 | 0.319 | 0.295 | 64.8 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.848 | 2.351 | 3.360 | 0.381 | 2.850 | 2.822 | 12.5 | 1.00× |
| tebako-ruby | 5 | 3.031 | 2.604 | 3.286 | 0.251 | 3.002 | 3.021 | 65.6 | 0.94× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 3.403 | 3.178 | 3.629 | 0.319 | 3.403 | 3.372 | 67.6 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.931 | 1.809 | 2.114 | 0.111 | 1.939 | 1.914 | 149.4 | 1.00× |
| tebako-ruby | 5 | 1.442 | 1.225 | 1.594 | 0.158 | 1.406 | 1.425 | 249.9 | 1.34× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.091 | 1.049 | 1.132 | 0.059 | 1.091 | 1.056 | 268.7 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.701 | 0.477 | 0.857 | 0.139 | 0.696 | 0.394 | 68.5 | — |
| tebako-ruby | 5 | 0.323 | 0.289 | 0.599 | 0.129 | 0.371 | 0.285 | 65.4 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.801 | 0.701 | 0.901 | 0.141 | 0.801 | 0.450 | 69.0 | — |
| tebako-ruby | 2 | 0.333 | 0.332 | 0.334 | 0.001 | 0.333 | 0.301 | 66.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.139 | 0.126 | 0.161 | 0.014 | 0.139 | 0.128 | 14.7 | 1.00× |
| tebako-ruby | 5 | 1.231 | 1.161 | 1.419 | 0.102 | 1.254 | 1.217 | 67.3 | 0.11× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.254 | 1.246 | 1.262 | 0.011 | 1.254 | 1.237 | 69.2 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.094 | 0.076 | 0.107 | 0.011 | 0.093 | 0.076 | 19.2 | 1.00× |
| tebako-ruby | 5 | 0.297 | 0.264 | 0.330 | 0.029 | 0.300 | 0.276 | 71.5 | 0.32× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.284 | 0.272 | 0.295 | 0.016 | 0.284 | 0.267 | 70.2 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-fib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-stdlib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-ioread / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-statloop / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20261215.0925.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.220 | 0.192 | 0.361 | 0.079 | 0.257 | 0.196 | 25.3 | 1.00× |
| tebako-java | 5 | 2.741 | 2.316 | 3.768 | 0.588 | 2.820 | 2.441 | 155.4 | 0.08× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.520 | 2.277 | 2.763 | 0.343 | 2.520 | 2.138 | 155.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 19.239 | 18.694 | 20.214 | 0.673 | 19.511 | 19.242 | 25.8 | 1.00× |
| tebako-java | 5 | 22.133 | 21.328 | 23.207 | 0.689 | 22.223 | 21.880 | 156.1 | 0.87× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 23.657 | 23.557 | 23.757 | 0.141 | 23.657 | 23.020 | 156.2 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 2.734 | 2.561 | 3.231 | 0.255 | 2.795 | 2.870 | 34.6 | 1.00× |
| tebako-java | 5 | 4.643 | 4.351 | 6.352 | 0.816 | 4.985 | 4.576 | 230.3 | 0.59× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 4.784 | 4.305 | 5.263 | 0.677 | 4.784 | 4.416 | 230.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.020 | 0.880 | 1.124 | 0.105 | 1.011 | 1.798 | 68.7 | 1.00× |
| tebako-java | 5 | 3.947 | 3.451 | 4.765 | 0.501 | 3.964 | 4.329 | 176.2 | 0.26× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 3.910 | 3.771 | 4.048 | 0.196 | 3.910 | 4.050 | 175.8 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.565 | 0.498 | 0.642 | 0.058 | 0.575 | 1.106 | 64.1 | 1.00× |
| tebako-java | 5 | 3.257 | 2.805 | 3.964 | 0.479 | 3.306 | 3.257 | 168.1 | 0.17× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 3.007 | 2.804 | 3.211 | 0.288 | 3.007 | 3.090 | 169.1 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.060 | 0.057 | 0.073 | 0.006 | 0.062 | 0.053 | 8.7 | 1.00× |
| tebako-python | 5 | 1.237 | 1.174 | 1.284 | 0.040 | 1.231 | 1.195 | 128.7 | 0.05× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.284 | 1.276 | 1.292 | 0.011 | 1.284 | 1.236 | 128.7 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 35.496 | 34.027 | 41.988 | 3.885 | 37.405 | 35.402 | 8.8 | 1.00× |
| tebako-python | 5 | 38.957 | 37.816 | 47.541 | 4.038 | 40.497 | 38.772 | 128.7 | 0.91× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 38.564 | 38.547 | 38.580 | 0.023 | 38.564 | 38.401 | 128.7 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.573 | 1.567 | 1.688 | 0.052 | 1.600 | 1.563 | 9.8 | 1.00× |
| tebako-python | 5 | 2.317 | 2.165 | 2.543 | 0.156 | 2.352 | 2.261 | 195.0 | 0.68× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 2.490 | 2.408 | 2.572 | 0.116 | 2.490 | 2.441 | 194.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 6.644 | 6.033 | 8.263 | 0.929 | 6.978 | 6.629 | 17.7 | 1.00× |
| tebako-python | 5 | 3.643 | 3.471 | 3.998 | 0.223 | 3.721 | 3.596 | 135.9 | 1.82× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 3.975 | 3.890 | 4.060 | 0.121 | 3.975 | 3.918 | 135.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.114 | 0.104 | 0.129 | 0.009 | 0.116 | 0.105 | 14.0 | 1.00× |
| tebako-python | 5 | 1.496 | 1.462 | 1.691 | 0.092 | 1.535 | 1.436 | 137.9 | 0.08× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.663 | 1.636 | 1.689 | 0.037 | 1.663 | 1.609 | 140.3 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.149 | 0.128 | 0.162 | 0.013 | 0.146 | 0.137 | 9.7 | 1.00× |
| tebako-ruby | 5 | 0.552 | 0.535 | 0.908 | 0.159 | 0.632 | 0.541 | 59.5 | 0.27× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.644 | 0.593 | 0.694 | 0.071 | 0.644 | 0.630 | 59.8 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 10.652 | 10.284 | 11.849 | 0.597 | 10.823 | 10.616 | 9.6 | 1.00× |
| tebako-ruby | 5 | 6.117 | 5.752 | 6.384 | 0.283 | 6.098 | 6.091 | 59.4 | 1.74× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 5.889 | 5.659 | 6.119 | 0.325 | 5.889 | 5.870 | 59.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 4.583 | 4.440 | 5.322 | 0.355 | 4.696 | 4.555 | 74.5 | 1.00× |
| tebako-ruby | 5 | 5.407 | 4.976 | 6.021 | 0.439 | 5.401 | 5.388 | 172.6 | 0.85× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 5.617 | 5.228 | 6.006 | 0.550 | 5.617 | 5.591 | 172.6 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 1.892 | 1.793 | 1.996 | 0.082 | 1.909 | 1.804 | 67.0 | — |
| tebako-ruby | 5 | 0.858 | 0.805 | 1.163 | 0.144 | 0.918 | 0.830 | 59.7 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 2.210 | 2.131 | 2.289 | 0.112 | 2.210 | 2.093 | 67.0 | — |
| tebako-ruby | 2 | 0.811 | 0.798 | 0.824 | 0.019 | 0.811 | 0.774 | 60.0 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.391 | 0.381 | 0.441 | 0.025 | 0.404 | 0.385 | 11.7 | 1.00× |
| tebako-ruby | 5 | 2.608 | 2.495 | 3.078 | 0.230 | 2.708 | 2.591 | 61.9 | 0.15× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.655 | 2.582 | 2.728 | 0.103 | 2.655 | 2.632 | 62.0 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.223 | 0.218 | 0.255 | 0.015 | 0.228 | 0.218 | 14.6 | 1.00× |
| tebako-ruby | 5 | 0.678 | 0.581 | 0.910 | 0.129 | 0.700 | 0.657 | 63.7 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.635 | 0.617 | 0.653 | 0.026 | 0.635 | 0.620 | 63.5 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-fib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-stdlib / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-ioread / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-statloop / on-system-python [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261213.340.1
Versions: tebako 2.8.113

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.063 | 0.061 | 0.071 | 0.004 | 0.064 | 0.078 | 331.0 | 1.00× |
| tebako-java | 5 | 1.175 | 0.874 | 1.285 | 0.165 | 1.155 | 0.734 | 463.0 | 0.05× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.846 | 0.775 | 0.917 | 0.101 | 0.846 | 0.727 | 463.5 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 9.702 | 9.562 | 9.798 | 0.091 | 9.685 | 9.625 | 331.6 | 1.00× |
| tebako-java | 5 | 10.432 | 10.330 | 10.501 | 0.061 | 10.424 | 10.344 | 463.3 | 0.93× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.809 | 10.478 | 11.139 | 0.467 | 10.809 | 10.406 | 463.5 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.958 | 1.905 | 2.047 | 0.055 | 1.962 | 2.078 | 337.3 | 1.00× |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.816 | 0.784 | 0.882 | 0.039 | 0.820 | 1.266 | 349.8 | 1.00× |
| tebako-java | 5 | 1.145 | 1.044 | 1.543 | 0.254 | 1.268 | 1.375 | 476.5 | 0.71× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.327 | 1.291 | 1.363 | 0.051 | 1.327 | 1.438 | 478.6 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.228 | 0.222 | 0.250 | 0.011 | 0.233 | 0.547 | 338.2 | 1.00× |
| tebako-java | 5 | 1.205 | 1.038 | 1.356 | 0.117 | 1.204 | 1.172 | 470.8 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.041 | 1.034 | 1.047 | 0.009 | 1.041 | 1.234 | 470.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.125 | 0.124 | 0.161 | 0.016 | 0.135 | 0.125 | 51.5 | 1.00× |
| tebako-ruby | 5 | 0.240 | 0.234 | 0.284 | 0.022 | 0.252 | 0.234 | 68.4 | 0.52× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.240 | 0.238 | 0.242 | 0.003 | 0.240 | 0.227 | 68.7 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.650 | 1.637 | 1.686 | 0.020 | 1.654 | 1.641 | 51.6 | 1.00× |
| tebako-ruby | 5 | 1.882 | 1.860 | 1.902 | 0.016 | 1.880 | 1.875 | 68.4 | 0.88× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.942 | 1.910 | 1.974 | 0.045 | 1.942 | 1.898 | 68.6 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 3.713 | 3.583 | 3.774 | 0.078 | 3.708 | 3.703 | 117.7 | 1.00× |
| tebako-ruby | 5 | 2.145 | 2.038 | 2.165 | 0.051 | 2.127 | 2.141 | 134.5 | 1.73× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.104 | 2.061 | 2.147 | 0.061 | 2.104 | 2.078 | 134.6 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.544 | 0.471 | 0.822 | 0.164 | 0.617 | 0.484 | 36.4 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.675 | 0.472 | 0.878 | 0.287 | 0.675 | 0.469 | 36.3 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.954 | 1.882 | 1.964 | 0.035 | 1.940 | 1.938 | 53.8 | 1.00× |
| tebako-ruby | 5 | 1.331 | 1.322 | 1.348 | 0.010 | 1.333 | 1.312 | 69.0 | 1.47× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.336 | 1.320 | 1.352 | 0.022 | 1.336 | 1.336 | 69.2 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.169 | 0.162 | 0.170 | 0.004 | 0.167 | 0.141 | 52.9 | 1.00× |
| tebako-ruby | 5 | 0.265 | 0.262 | 0.269 | 0.003 | 0.265 | 0.266 | 69.1 | 0.64× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.262 | 0.260 | 0.263 | 0.002 | 0.262 | 0.266 | 69.3 | — |

Unavailable arms:

- ruby-boot / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-fib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-stdlib / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-ioread / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- ruby-statloop / on-system-ruby [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- python-boot / on-system-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-boot / tebako-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-fib / on-system-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-fib / tebako-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-stdlib / on-system-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-stdlib / tebako-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-ioread / on-system-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-ioread / tebako-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-statloop / on-system-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- python-statloop / tebako-python: unavailable — platforms.yaml declares this gap: the python runtime's windows tier has not shipped
- java-boot / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-fib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-stdlib / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-ioread / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison
- java-statloop / on-system-java [cold]: unavailable — on-system arms have no cold story — the toolchain's provisioning time is not tebako's comparison

Failed runs:

- ruby-spawn / tebako-ruby [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)
- java-ioread / tebako-java [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

---

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
