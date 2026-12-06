# tebako benchmark report — runtime-on-system-vs-tebako

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.034 | 0.024 | 0.038 | 0.006 | 0.033 | 0.032 | 35.9 | 1.00× |
| tebako-java | 5 | 0.744 | 0.736 | 0.745 | 0.003 | 0.742 | 0.744 | 173.2 | 0.05× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.745 | 0.743 | 0.748 | 0.004 | 0.745 | 0.747 | 173.2 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.553 | 7.551 | 7.559 | 0.004 | 7.555 | 7.558 | 37.3 | 1.00× |
| tebako-java | 5 | 8.260 | 8.256 | 8.268 | 0.004 | 8.261 | 8.267 | 173.2 | 0.91× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.261 | 8.259 | 8.263 | 0.003 | 8.261 | 8.267 | 173.2 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.734 | 0.716 | 0.750 | 0.015 | 0.732 | 0.788 | 44.8 | 1.00× |
| tebako-java | 5 | 1.341 | 1.329 | 1.364 | 0.013 | 1.343 | 1.394 | 200.8 | 0.55× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.348 | 1.347 | 1.349 | 0.002 | 1.348 | 1.394 | 200.9 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.215 | 0.199 | 0.222 | 0.009 | 0.213 | 0.411 | 67.6 | 1.00× |
| tebako-java | 5 | 1.032 | 1.017 | 1.042 | 0.009 | 1.031 | 1.337 | 173.2 | 0.21× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.033 | 1.030 | 1.035 | 0.004 | 1.033 | 1.336 | 173.2 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.155 | 0.149 | 0.180 | 0.012 | 0.159 | 0.353 | 78.6 | 1.00× |
| tebako-java | 5 | 0.871 | 0.862 | 0.882 | 0.008 | 0.871 | 1.056 | 173.2 | 0.18× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.869 | 0.866 | 0.872 | 0.004 | 0.869 | 1.060 | 173.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.013 | 0.011 | 0.013 | 0.001 | 0.012 | 0.011 | 8.6 | 1.00× |
| tebako-python | 5 | 0.342 | 0.341 | 0.345 | 0.002 | 0.343 | 0.342 | 185.7 | 0.04× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.344 | 0.343 | 0.345 | 0.001 | 0.344 | 0.342 | 185.7 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 12.120 | 12.059 | 12.142 | 0.035 | 12.111 | 12.118 | 8.7 | 1.00× |
| tebako-python | 5 | 12.608 | 12.587 | 12.628 | 0.015 | 12.606 | 12.605 | 185.7 | 0.96× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 12.618 | 12.617 | 12.619 | 0.001 | 12.618 | 12.617 | 185.7 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.426 | 0.413 | 0.430 | 0.007 | 0.424 | 0.425 | 9.7 | 1.00× |
| tebako-python | 5 | 0.637 | 0.626 | 0.641 | 0.006 | 0.634 | 0.635 | 186.0 | 0.67× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.644 | 0.637 | 0.651 | 0.010 | 0.644 | 0.642 | 186.0 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.812 | 1.807 | 1.827 | 0.009 | 1.816 | 1.809 | 16.6 | 1.00× |
| tebako-python | 5 | 3.804 | 3.777 | 3.823 | 0.018 | 3.804 | 3.802 | 185.7 | 0.48× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 3.798 | 3.782 | 3.813 | 0.022 | 3.798 | 3.796 | 185.7 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.030 | 0.030 | 0.030 | 0.000 | 0.030 | 0.028 | 16.4 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.051 | 0.050 | 0.053 | 0.001 | 0.051 | 0.050 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.244 | 0.244 | 0.245 | 0.000 | 0.244 | 0.243 | 74.4 | 0.21× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.243 | 0.243 | 0.244 | 0.001 | 0.243 | 0.243 | 74.3 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.236 | 2.223 | 2.252 | 0.012 | 2.235 | 2.234 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.493 | 2.478 | 2.632 | 0.064 | 2.518 | 2.493 | 74.4 | 0.90× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.530 | 2.500 | 2.560 | 0.042 | 2.530 | 2.530 | 74.4 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.651 | 0.628 | 0.664 | 0.015 | 0.649 | 0.651 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.177 | 1.158 | 1.264 | 0.042 | 1.191 | 1.176 | 197.0 | 0.55× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.164 | 1.158 | 1.170 | 0.008 | 1.164 | 1.163 | 196.8 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.201 | 0.199 | 0.203 | 0.001 | 0.201 | 0.200 | 67.9 | — |
| tebako-ruby | 5 | 0.570 | 0.570 | 0.574 | 0.002 | 0.571 | 0.570 | 74.6 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.249 | 0.201 | 0.297 | 0.068 | 0.249 | 0.199 | 67.8 | — |
| tebako-ruby | 2 | 0.570 | 0.570 | 0.570 | 0.000 | 0.570 | 0.569 | 74.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.103 | 0.103 | 0.103 | 0.000 | 0.103 | 0.101 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.153 | 1.151 | 1.160 | 0.003 | 1.155 | 1.152 | 77.3 | 0.09× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.155 | 1.154 | 1.157 | 0.002 | 1.155 | 1.154 | 77.3 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.086 | 0.086 | 0.088 | 0.001 | 0.087 | 0.086 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.265 | 0.265 | 0.267 | 0.001 | 0.266 | 0.265 | 78.3 | 0.32× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.265 | 0.265 | 0.265 | 0.000 | 0.265 | 0.264 | 78.0 | — |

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

Failed runs:

- python-stdlib / tebako-python [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## linux-gnu-x86_64

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15983.9 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.032 | 0.028 | 0.034 | 0.002 | 0.031 | 0.031 | 37.6 | 1.00× |
| tebako-java | 5 | 0.703 | 0.688 | 0.725 | 0.016 | 0.709 | 0.705 | 182.2 | 0.05× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.720 | 0.684 | 0.757 | 0.051 | 0.720 | 0.723 | 181.8 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 6.395 | 6.365 | 6.413 | 0.020 | 6.393 | 6.400 | 39.1 | 1.00× |
| tebako-java | 5 | 7.068 | 7.042 | 7.201 | 0.079 | 7.114 | 7.074 | 182.1 | 0.90× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 7.045 | 7.038 | 7.053 | 0.010 | 7.045 | 7.049 | 182.3 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.518 | 0.500 | 0.526 | 0.010 | 0.515 | 0.584 | 48.7 | 1.00× |
| tebako-java | 5 | 1.147 | 1.137 | 1.272 | 0.057 | 1.171 | 1.219 | 208.3 | 0.45× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.157 | 1.157 | 1.157 | 0.000 | 1.157 | 1.220 | 208.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.201 | 0.196 | 0.212 | 0.006 | 0.202 | 0.399 | 72.6 | 1.00× |
| tebako-java | 5 | 0.902 | 0.892 | 0.933 | 0.017 | 0.910 | 1.144 | 182.3 | 0.22× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.917 | 0.904 | 0.930 | 0.019 | 0.917 | 1.157 | 182.3 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.143 | 0.126 | 0.149 | 0.010 | 0.140 | 0.322 | 81.9 | 1.00× |
| tebako-java | 5 | 0.815 | 0.799 | 0.831 | 0.013 | 0.812 | 0.936 | 182.1 | 0.18× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.809 | 0.804 | 0.815 | 0.008 | 0.809 | 0.992 | 182.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.011 | 0.011 | 0.011 | 0.000 | 0.011 | 0.009 | 9.5 | 1.00× |
| tebako-python | 5 | 0.340 | 0.331 | 0.400 | 0.029 | 0.349 | 0.339 | 194.6 | 0.03× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.342 | 0.339 | 0.345 | 0.004 | 0.342 | 0.340 | 194.4 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 7.264 | 7.084 | 7.308 | 0.102 | 7.209 | 7.263 | 9.5 | 1.00× |
| tebako-python | 5 | 7.304 | 7.002 | 7.437 | 0.164 | 7.263 | 7.302 | 194.6 | 0.99× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 7.103 | 7.090 | 7.116 | 0.018 | 7.103 | 7.101 | 193.6 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.287 | 0.281 | 0.294 | 0.005 | 0.288 | 0.286 | 10.5 | 1.00× |
| tebako-python | 5 | 0.629 | 0.620 | 0.676 | 0.024 | 0.642 | 0.628 | 194.9 | 0.46× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.626 | 0.624 | 0.629 | 0.003 | 0.626 | 0.625 | 194.8 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 2.026 | 1.883 | 2.082 | 0.076 | 1.999 | 2.024 | 17.5 | 1.00× |
| tebako-python | 5 | 2.275 | 2.270 | 2.342 | 0.030 | 2.291 | 2.273 | 194.2 | 0.89× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 2.332 | 2.321 | 2.343 | 0.016 | 2.332 | 2.330 | 194.6 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.023 | 0.023 | 0.025 | 0.001 | 0.024 | 0.022 | 17.5 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.046 | 0.046 | 0.046 | 0.000 | 0.046 | 0.045 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.214 | 0.210 | 0.217 | 0.002 | 0.214 | 0.213 | 82.6 | 0.21× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.212 | 0.210 | 0.215 | 0.003 | 0.212 | 0.212 | 82.8 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.527 | 1.498 | 1.567 | 0.031 | 1.534 | 1.527 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.351 | 1.322 | 1.373 | 0.024 | 1.347 | 1.349 | 82.8 | 1.13× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.398 | 1.374 | 1.423 | 0.034 | 1.398 | 1.397 | 82.4 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.489 | 0.476 | 0.505 | 0.011 | 0.489 | 0.487 | 94.1 | 1.00× |
| tebako-ruby | 5 | 1.782 | 1.081 | 1.957 | 0.376 | 1.586 | 1.781 | 205.2 | 0.27× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.431 | 1.071 | 1.790 | 0.508 | 1.431 | 1.430 | 205.2 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.238 | 0.231 | 0.241 | 0.004 | 0.237 | 0.235 | 75.0 | — |
| tebako-ruby | 5 | 0.467 | 0.456 | 0.474 | 0.008 | 0.467 | 0.466 | 82.9 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.264 | 0.239 | 0.289 | 0.035 | 0.264 | 0.241 | 74.2 | — |
| tebako-ruby | 2 | 0.456 | 0.454 | 0.458 | 0.002 | 0.456 | 0.455 | 82.6 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.117 | 0.110 | 0.123 | 0.006 | 0.116 | 0.115 | 30.9 | 1.00× |
| tebako-ruby | 5 | 0.769 | 0.767 | 0.831 | 0.027 | 0.783 | 0.768 | 85.5 | 0.15× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.781 | 0.771 | 0.791 | 0.014 | 0.781 | 0.779 | 85.5 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.065 | 0.065 | 0.068 | 0.001 | 0.066 | 0.065 | 34.4 | 1.00× |
| tebako-ruby | 5 | 0.225 | 0.214 | 0.256 | 0.017 | 0.229 | 0.223 | 87.5 | 0.29× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.226 | 0.225 | 0.227 | 0.001 | 0.226 | 0.224 | 87.5 | — |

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

Failed runs:

- python-stdlib / tebako-python [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## linux-musl-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.032 | 0.030 | 0.035 | 0.002 | 0.032 | 0.031 | 35.9 | 1.00× |
| tebako-java | 5 | 0.961 | 0.947 | 0.967 | 0.008 | 0.959 | 0.956 | 174.7 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.956 | 0.938 | 0.974 | 0.025 | 0.956 | 0.955 | 174.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.560 | 7.556 | 7.643 | 0.037 | 7.576 | 7.565 | 37.2 | 1.00× |
| tebako-java | 5 | 8.488 | 8.483 | 8.490 | 0.003 | 8.487 | 8.496 | 174.7 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.485 | 8.472 | 8.498 | 0.018 | 8.485 | 8.491 | 174.7 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.830 | 0.806 | 0.857 | 0.021 | 0.829 | 0.886 | 44.9 | 1.00× |
| tebako-java | 5 | 1.711 | 1.687 | 1.738 | 0.018 | 1.712 | 1.773 | 204.2 | 0.48× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.692 | 1.691 | 1.694 | 0.002 | 1.692 | 1.756 | 204.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.199 | 0.184 | 0.204 | 0.008 | 0.197 | 0.379 | 65.3 | 1.00× |
| tebako-java | 5 | 1.265 | 1.255 | 1.273 | 0.007 | 1.265 | 1.599 | 174.7 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.278 | 1.269 | 1.288 | 0.014 | 1.278 | 1.599 | 174.7 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.170 | 0.153 | 0.178 | 0.009 | 0.167 | 0.359 | 78.5 | 1.00× |
| tebako-java | 5 | 1.097 | 1.081 | 1.113 | 0.013 | 1.099 | 1.322 | 174.7 | 0.16× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.111 | 1.090 | 1.131 | 0.029 | 1.111 | 1.329 | 174.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.053 | 0.053 | 0.055 | 0.001 | 0.054 | 0.052 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.259 | 0.255 | 0.260 | 0.002 | 0.258 | 0.257 | 76.2 | 0.20× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.257 | 0.255 | 0.260 | 0.003 | 0.257 | 0.256 | 76.1 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.242 | 2.226 | 2.267 | 0.017 | 2.242 | 2.242 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.570 | 2.545 | 2.591 | 0.017 | 2.568 | 2.569 | 76.2 | 0.87× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.573 | 2.564 | 2.582 | 0.013 | 2.573 | 2.572 | 76.1 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.680 | 0.656 | 0.685 | 0.011 | 0.676 | 0.679 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.750 | 1.205 | 1.809 | 0.306 | 1.549 | 1.750 | 199.5 | 0.39× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.474 | 1.176 | 1.771 | 0.420 | 1.474 | 1.473 | 199.5 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.225 | 0.221 | 0.242 | 0.008 | 0.227 | 0.222 | 69.5 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.224 | 0.224 | 0.225 | 0.001 | 0.224 | 0.223 | 69.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.103 | 0.102 | 0.105 | 0.001 | 0.103 | 0.101 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.237 | 1.236 | 1.239 | 0.001 | 1.237 | 1.236 | 79.1 | 0.08× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.237 | 1.235 | 1.240 | 0.004 | 1.237 | 1.237 | 79.0 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.088 | 0.088 | 0.090 | 0.001 | 0.089 | 0.088 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.279 | 0.278 | 0.282 | 0.002 | 0.280 | 0.278 | 81.4 | 0.32× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.278 | 0.278 | 0.278 | 0.000 | 0.278 | 0.277 | 81.4 | — |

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
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.032 | 0.027 | 0.038 | 0.004 | 0.032 | 0.034 | 36.9 | 1.00× |
| tebako-java | 5 | 1.167 | 1.160 | 1.183 | 0.009 | 1.169 | 1.167 | 175.6 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.189 | 1.182 | 1.196 | 0.010 | 1.189 | 1.187 | 175.6 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 9.096 | 9.092 | 9.110 | 0.007 | 9.099 | 9.105 | 39.1 | 1.00× |
| tebako-java | 5 | 10.252 | 10.219 | 10.290 | 0.027 | 10.254 | 10.261 | 175.6 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.305 | 10.281 | 10.328 | 0.033 | 10.305 | 10.312 | 175.6 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.845 | 0.844 | 0.860 | 0.007 | 0.849 | 0.918 | 48.7 | 1.00× |
| tebako-java | 5 | 1.721 | 1.705 | 1.902 | 0.083 | 1.754 | 1.802 | 209.6 | 0.49× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.715 | 1.710 | 1.719 | 0.006 | 1.715 | 1.786 | 209.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.231 | 0.228 | 0.234 | 0.002 | 0.231 | 0.457 | 70.1 | 1.00× |
| tebako-java | 5 | 1.483 | 1.467 | 1.486 | 0.008 | 1.480 | 1.810 | 175.6 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.487 | 1.481 | 1.493 | 0.009 | 1.487 | 1.816 | 175.6 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.181 | 0.170 | 0.183 | 0.006 | 0.178 | 0.404 | 81.8 | 1.00× |
| tebako-java | 5 | 1.323 | 1.311 | 1.351 | 0.017 | 1.330 | 1.616 | 175.6 | 0.14× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.332 | 1.322 | 1.341 | 0.014 | 1.332 | 1.588 | 175.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.055 | 0.055 | 0.057 | 0.001 | 0.056 | 0.054 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.268 | 0.266 | 0.270 | 0.002 | 0.268 | 0.267 | 79.4 | 0.20× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.267 | 0.265 | 0.268 | 0.002 | 0.267 | 0.266 | 79.6 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.272 | 2.266 | 2.371 | 0.045 | 2.298 | 2.270 | 28.3 | 1.00× |
| tebako-ruby | 5 | 2.100 | 2.079 | 2.129 | 0.020 | 2.106 | 2.099 | 79.9 | 1.08× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.102 | 2.096 | 2.108 | 0.008 | 2.102 | 2.101 | 79.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.672 | 0.656 | 0.699 | 0.017 | 0.678 | 0.671 | 94.1 | 1.00× |
| tebako-ruby | 5 | 1.839 | 1.306 | 1.897 | 0.246 | 1.742 | 1.837 | 201.9 | 0.37× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.604 | 1.317 | 1.891 | 0.407 | 1.604 | 1.604 | 202.1 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.299 | 0.293 | 0.334 | 0.016 | 0.305 | 0.296 | 71.7 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.299 | 0.297 | 0.301 | 0.003 | 0.299 | 0.297 | 71.2 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.132 | 0.131 | 0.132 | 0.000 | 0.132 | 0.130 | 30.9 | 1.00× |
| tebako-ruby | 5 | 1.106 | 1.094 | 1.119 | 0.011 | 1.105 | 1.105 | 82.5 | 0.12× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.099 | 1.098 | 1.100 | 0.002 | 1.099 | 1.098 | 83.0 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.084 | 0.082 | 0.084 | 0.001 | 0.083 | 0.082 | 34.6 | 1.00× |
| tebako-ruby | 5 | 0.286 | 0.284 | 0.288 | 0.002 | 0.287 | 0.286 | 84.2 | 0.29× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.287 | 0.286 | 0.288 | 0.001 | 0.287 | 0.287 | 84.6 | — |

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

Runner: macos-15 · aarch64 · 3 cpus · 7168.0 GiB · image macos15/20261130.0572.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.055 | 0.039 | 0.071 | 0.012 | 0.056 | 0.043 | 34.0 | 1.00× |
| tebako-java | 5 | 1.492 | 1.323 | 1.735 | 0.152 | 1.494 | 1.187 | 190.7 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.119 | 1.055 | 1.184 | 0.091 | 1.119 | 1.012 | 190.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 9.908 | 9.715 | 10.152 | 0.171 | 9.920 | 9.884 | 35.0 | 1.00× |
| tebako-java | 5 | 11.168 | 10.827 | 12.964 | 0.849 | 11.471 | 10.944 | 191.5 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 13.593 | 12.364 | 14.821 | 1.738 | 13.593 | 13.262 | 191.7 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.984 | 0.799 | 1.104 | 0.118 | 0.987 | 0.983 | 43.8 | 1.00× |
| tebako-java | 5 | 1.656 | 1.469 | 1.850 | 0.159 | 1.659 | 1.603 | 266.5 | 0.59× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.525 | 1.461 | 1.588 | 0.090 | 1.525 | 1.378 | 266.8 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.259 | 0.228 | 0.342 | 0.044 | 0.269 | 0.325 | 61.7 | 1.00× |
| tebako-java | 5 | 1.300 | 1.269 | 1.575 | 0.130 | 1.365 | 1.330 | 215.1 | 0.20× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.462 | 1.458 | 1.465 | 0.005 | 1.462 | 1.494 | 217.0 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.242 | 0.197 | 0.267 | 0.032 | 0.234 | 0.297 | 73.9 | 1.00× |
| tebako-java | 5 | 1.387 | 1.223 | 1.420 | 0.078 | 1.353 | 1.298 | 230.9 | 0.17× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.218 | 1.194 | 1.241 | 0.033 | 1.218 | 1.247 | 229.8 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.039 | 0.035 | 0.053 | 0.008 | 0.041 | 0.027 | 11.7 | 1.00× |
| tebako-python | 5 | 0.378 | 0.344 | 0.431 | 0.036 | 0.383 | 0.336 | 132.2 | 0.10× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.328 | 0.326 | 0.329 | 0.002 | 0.328 | 0.301 | 131.5 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 10.834 | 9.191 | 11.299 | 0.906 | 10.440 | 10.621 | 11.5 | 1.00× |
| tebako-python | 5 | 11.611 | 10.855 | 14.920 | 1.624 | 12.336 | 11.576 | 132.4 | 0.93× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 11.536 | 11.465 | 11.608 | 0.101 | 11.536 | 11.479 | 131.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.818 | 0.679 | 0.971 | 0.107 | 0.827 | 0.804 | 13.7 | 1.00× |
| tebako-python | 5 | 0.747 | 0.569 | 0.849 | 0.102 | 0.733 | 0.728 | 199.5 | 1.10× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.723 | 0.722 | 0.724 | 0.002 | 0.723 | 0.691 | 198.1 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 2.102 | 1.916 | 2.188 | 0.122 | 2.074 | 2.093 | 20.4 | 1.00× |
| tebako-python | 5 | 4.036 | 3.997 | 4.156 | 0.071 | 4.062 | 4.010 | 141.5 | 0.52× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 4.392 | 4.307 | 4.476 | 0.120 | 4.392 | 4.367 | 143.6 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.059 | 0.055 | 0.062 | 0.003 | 0.058 | 0.045 | 18.1 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.048 | 0.036 | 0.062 | 0.012 | 0.048 | 0.034 | 12.5 | 1.00× |
| tebako-ruby | 5 | 0.212 | 0.192 | 0.230 | 0.014 | 0.211 | 0.198 | 65.1 | 0.23× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.224 | 0.224 | 0.224 | 0.000 | 0.224 | 0.204 | 65.6 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.317 | 2.235 | 2.358 | 0.054 | 2.298 | 2.287 | 12.7 | 1.00× |
| tebako-ruby | 5 | 2.469 | 2.450 | 2.534 | 0.034 | 2.484 | 2.461 | 67.1 | 0.94× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.526 | 2.520 | 2.532 | 0.008 | 2.526 | 2.510 | 66.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.615 | 1.611 | 1.795 | 0.079 | 1.663 | 1.610 | 151.8 | 1.00× |
| tebako-ruby | 5 | 1.033 | 0.951 | 1.525 | 0.246 | 1.143 | 1.013 | 270.1 | 1.56× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.102 | 1.033 | 1.172 | 0.098 | 1.102 | 1.085 | 269.7 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 1.029 | 0.732 | 1.371 | 0.236 | 1.048 | 0.731 | 69.9 | — |
| tebako-ruby | 5 | 0.483 | 0.381 | 0.527 | 0.056 | 0.463 | 0.368 | 66.5 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 1.360 | 1.033 | 1.687 | 0.462 | 1.360 | 0.793 | 69.0 | — |
| tebako-ruby | 2 | 0.524 | 0.486 | 0.561 | 0.053 | 0.524 | 0.494 | 65.6 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.120 | 0.113 | 0.127 | 0.005 | 0.120 | 0.115 | 14.7 | 1.00× |
| tebako-ruby | 5 | 1.178 | 1.130 | 1.190 | 0.028 | 1.163 | 1.161 | 68.2 | 0.10× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.333 | 1.269 | 1.397 | 0.091 | 1.333 | 1.323 | 67.5 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.064 | 0.059 | 0.084 | 0.012 | 0.070 | 0.058 | 19.0 | 1.00× |
| tebako-ruby | 5 | 0.236 | 0.226 | 0.240 | 0.005 | 0.235 | 0.218 | 70.4 | 0.27× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.231 | 0.223 | 0.238 | 0.011 | 0.231 | 0.218 | 70.4 | — |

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

Failed runs:

- python-stdlib / tebako-python [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## macos-x86_64

Runner: macos-15-intel · x86_64 · 4 cpus · 14336.0 GiB · image macos15/20260824.0482.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.107 | 0.097 | 0.279 | 0.078 | 0.140 | 0.098 | 25.3 | 1.00× |
| tebako-java | 5 | 1.433 | 1.229 | 1.767 | 0.229 | 1.518 | 1.233 | 155.4 | 0.07× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.467 | 1.219 | 1.716 | 0.351 | 1.467 | 1.137 | 155.4 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 11.353 | 11.273 | 11.451 | 0.077 | 11.357 | 11.336 | 25.8 | 1.00× |
| tebako-java | 5 | 12.628 | 12.545 | 12.672 | 0.053 | 12.621 | 12.536 | 156.1 | 0.90× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 12.507 | 12.418 | 12.595 | 0.125 | 12.507 | 12.453 | 156.3 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.455 | 1.364 | 1.589 | 0.081 | 1.463 | 1.522 | 34.6 | 1.00× |
| tebako-java | 5 | 2.724 | 2.378 | 2.921 | 0.246 | 2.651 | 2.417 | 230.4 | 0.53× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.404 | 2.388 | 2.419 | 0.021 | 2.404 | 2.450 | 230.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.509 | 0.498 | 0.724 | 0.097 | 0.551 | 0.830 | 69.1 | 1.00× |
| tebako-java | 5 | 1.775 | 1.725 | 2.227 | 0.227 | 1.903 | 2.092 | 176.5 | 0.29× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.768 | 1.684 | 1.852 | 0.119 | 1.768 | 2.085 | 176.4 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.392 | 0.291 | 0.429 | 0.054 | 0.370 | 0.603 | 63.8 | 1.00× |
| tebako-java | 5 | 1.733 | 1.601 | 1.992 | 0.165 | 1.759 | 1.712 | 168.9 | 0.23× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.641 | 1.420 | 1.863 | 0.313 | 1.641 | 1.592 | 170.6 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.039 | 0.033 | 0.043 | 0.004 | 0.038 | 0.030 | 8.7 | 1.00× |
| tebako-python | 5 | 0.543 | 0.471 | 0.553 | 0.036 | 0.525 | 0.486 | 129.9 | 0.07× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.514 | 0.466 | 0.562 | 0.068 | 0.514 | 0.472 | 129.9 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 22.099 | 21.748 | 27.715 | 2.578 | 23.621 | 22.092 | 8.8 | 1.00× |
| tebako-python | 5 | 44.322 | 44.112 | 55.573 | 5.006 | 47.453 | 44.278 | 129.7 | 0.50× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 44.170 | 44.161 | 44.178 | 0.012 | 44.170 | 44.101 | 129.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.866 | 0.846 | 0.930 | 0.035 | 0.881 | 0.864 | 9.8 | 1.00× |
| tebako-python | 5 | 1.143 | 1.125 | 1.240 | 0.046 | 1.160 | 1.119 | 196.1 | 0.76× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.129 | 1.126 | 1.132 | 0.005 | 1.129 | 1.112 | 195.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 3.544 | 3.501 | 3.661 | 0.069 | 3.570 | 3.540 | 17.5 | 1.00× |
| tebako-python | 5 | 4.996 | 4.930 | 5.069 | 0.053 | 5.001 | 4.981 | 136.8 | 0.71× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 5.034 | 4.958 | 5.110 | 0.108 | 5.034 | 4.998 | 137.1 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.060 | 0.058 | 0.066 | 0.003 | 0.061 | 0.057 | 14.0 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.118 | 0.103 | 0.136 | 0.013 | 0.119 | 0.102 | 9.6 | 1.00× |
| tebako-ruby | 5 | 0.439 | 0.422 | 0.640 | 0.091 | 0.481 | 0.427 | 59.5 | 0.27× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.410 | 0.406 | 0.415 | 0.007 | 0.410 | 0.394 | 59.7 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 7.687 | 7.237 | 8.252 | 0.398 | 7.711 | 7.645 | 9.7 | 1.00× |
| tebako-ruby | 5 | 4.467 | 4.060 | 6.754 | 1.099 | 4.854 | 4.450 | 59.5 | 1.72× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 4.629 | 4.509 | 4.748 | 0.169 | 4.629 | 4.607 | 59.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 3.561 | 3.433 | 4.016 | 0.238 | 3.652 | 3.554 | 74.5 | 1.00× |
| tebako-ruby | 5 | 4.563 | 4.026 | 4.891 | 0.375 | 4.443 | 4.546 | 172.6 | 0.78× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 4.126 | 4.105 | 4.147 | 0.030 | 4.126 | 4.111 | 173.0 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 1.239 | 1.187 | 1.484 | 0.117 | 1.289 | 1.076 | 67.0 | — |
| tebako-ruby | 5 | 0.631 | 0.568 | 0.796 | 0.098 | 0.659 | 0.552 | 59.7 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 1.480 | 1.463 | 1.497 | 0.024 | 1.480 | 1.056 | 67.0 | — |
| tebako-ruby | 2 | 0.610 | 0.600 | 0.620 | 0.014 | 0.610 | 0.556 | 59.7 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.307 | 0.269 | 0.513 | 0.099 | 0.340 | 0.290 | 11.7 | 1.00× |
| tebako-ruby | 5 | 1.918 | 1.782 | 2.055 | 0.105 | 1.901 | 1.903 | 62.0 | 0.16× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.797 | 1.756 | 1.837 | 0.057 | 1.797 | 1.787 | 61.9 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.146 | 0.131 | 0.163 | 0.012 | 0.147 | 0.139 | 14.6 | 1.00× |
| tebako-ruby | 5 | 0.483 | 0.433 | 0.555 | 0.047 | 0.487 | 0.450 | 63.3 | 0.30× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.452 | 0.449 | 0.455 | 0.004 | 0.452 | 0.439 | 63.4 | — |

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

Failed runs:

- python-stdlib / tebako-python [warm] #0 (exit 1): failed — warmup: exit 1 (expected 0)

## windows-ucrt64

Runner: windows-latest · x86_64 · 4 cpus · 16378.7 GiB · image win25-vs2026/20261129.326.1
Versions: tebako 2.8.91

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.062 | 0.060 | 0.072 | 0.005 | 0.064 | 0.094 | 331.1 | 1.00× |
| tebako-java | 5 | 0.741 | 0.724 | 0.780 | 0.021 | 0.745 | 0.750 | 463.2 | 0.08× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.736 | 0.731 | 0.742 | 0.008 | 0.736 | 0.742 | 463.4 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 12.005 | 11.933 | 12.027 | 0.038 | 11.994 | 11.984 | 331.2 | 1.00× |
| tebako-java | 5 | 12.612 | 12.599 | 12.662 | 0.027 | 12.622 | 12.562 | 463.7 | 0.95× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 12.630 | 12.630 | 12.631 | 0.000 | 12.630 | 12.602 | 463.5 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.638 | 1.584 | 1.679 | 0.040 | 1.639 | 1.734 | 337.4 | 1.00× |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.026 | 0.998 | 1.042 | 0.019 | 1.022 | 1.578 | 349.8 | 1.00× |
| tebako-java | 5 | 1.080 | 1.049 | 1.105 | 0.022 | 1.081 | 1.438 | 476.1 | 0.95× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.083 | 1.075 | 1.090 | 0.010 | 1.083 | 1.422 | 476.1 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.249 | 0.240 | 0.269 | 0.011 | 0.251 | 0.594 | 338.1 | 1.00× |
| tebako-java | 5 | 0.929 | 0.923 | 0.932 | 0.004 | 0.928 | 1.266 | 470.3 | 0.27× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.949 | 0.933 | 0.964 | 0.022 | 0.949 | 1.289 | 470.3 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.141 | 0.140 | 0.145 | 0.002 | 0.142 | 0.141 | 51.5 | 1.00× |
| tebako-ruby | 5 | 0.233 | 0.230 | 0.236 | 0.002 | 0.233 | 0.234 | 68.4 | 0.61× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.236 | 0.235 | 0.237 | 0.002 | 0.236 | 0.227 | 68.6 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.570 | 2.556 | 2.591 | 0.013 | 2.573 | 2.531 | 51.5 | 1.00× |
| tebako-ruby | 5 | 2.678 | 2.671 | 2.690 | 0.007 | 2.679 | 2.656 | 68.4 | 0.96× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.725 | 2.678 | 2.772 | 0.066 | 2.725 | 2.719 | 68.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.888 | 2.811 | 2.992 | 0.074 | 2.910 | 2.891 | 117.7 | 1.00× |
| tebako-ruby | 5 | 2.480 | 2.391 | 2.524 | 0.056 | 2.457 | 2.469 | 134.6 | 1.16× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.387 | 2.380 | 2.395 | 0.010 | 2.387 | 2.375 | 134.3 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.908 | 0.726 | 0.925 | 0.101 | 0.841 | 0.672 | 36.3 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.825 | 0.783 | 0.867 | 0.059 | 0.825 | 0.680 | 36.3 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.866 | 2.831 | 2.895 | 0.026 | 2.863 | 2.812 | 53.8 | 1.00× |
| tebako-ruby | 5 | 1.313 | 1.303 | 1.321 | 0.008 | 1.313 | 1.312 | 69.0 | 2.18× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.317 | 1.311 | 1.324 | 0.009 | 1.317 | 1.328 | 69.1 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.193 | 0.191 | 0.204 | 0.006 | 0.196 | 0.188 | 53.0 | 1.00× |
| tebako-ruby | 5 | 0.260 | 0.259 | 0.263 | 0.002 | 0.260 | 0.250 | 69.1 | 0.75× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.264 | 0.263 | 0.264 | 0.000 | 0.264 | 0.250 | 69.4 | — |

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

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15983.9 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
