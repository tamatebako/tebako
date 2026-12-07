# tebako benchmark report — runtime-on-system-vs-tebako

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.5 GiB · image ubuntu24-arm64/20261129.199.1
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.032 | 0.030 | 0.039 | 0.003 | 0.034 | 0.032 | 36.0 | 1.00× |
| tebako-java | 5 | 0.754 | 0.740 | 0.759 | 0.008 | 0.751 | 0.752 | 173.2 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.747 | 0.745 | 0.750 | 0.003 | 0.747 | 0.749 | 173.2 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.558 | 7.552 | 7.778 | 0.099 | 7.619 | 7.562 | 37.2 | 1.00× |
| tebako-java | 5 | 8.271 | 8.199 | 8.272 | 0.032 | 8.255 | 8.278 | 173.2 | 0.91× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.273 | 8.268 | 8.278 | 0.007 | 8.273 | 8.280 | 173.2 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.869 | 0.840 | 0.922 | 0.039 | 0.881 | 0.927 | 44.5 | 1.00× |
| tebako-java | 5 | 1.510 | 1.500 | 1.539 | 0.016 | 1.517 | 1.567 | 200.8 | 0.58× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.564 | 1.559 | 1.569 | 0.007 | 1.564 | 1.621 | 201.1 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.193 | 0.180 | 0.222 | 0.018 | 0.199 | 0.360 | 64.2 | 1.00× |
| tebako-java | 5 | 1.026 | 1.011 | 1.051 | 0.017 | 1.031 | 1.328 | 173.2 | 0.19× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.043 | 1.026 | 1.060 | 0.024 | 1.043 | 1.367 | 173.2 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.168 | 0.155 | 0.177 | 0.009 | 0.166 | 0.355 | 78.6 | 1.00× |
| tebako-java | 5 | 0.874 | 0.868 | 0.898 | 0.013 | 0.880 | 1.069 | 173.2 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.880 | 0.864 | 0.895 | 0.022 | 0.880 | 1.082 | 173.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.013 | 0.011 | 0.013 | 0.001 | 0.013 | 0.011 | 8.7 | 1.00× |
| tebako-python | 5 | 0.349 | 0.347 | 0.351 | 0.002 | 0.349 | 0.348 | 185.7 | 0.04× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.352 | 0.351 | 0.353 | 0.001 | 0.352 | 0.350 | 185.7 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 12.138 | 12.079 | 12.323 | 0.094 | 12.163 | 12.137 | 8.7 | 1.00× |
| tebako-python | 5 | 12.584 | 12.575 | 12.603 | 0.013 | 12.588 | 12.583 | 185.7 | 0.96× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 12.556 | 12.552 | 12.559 | 0.005 | 12.556 | 12.553 | 185.7 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.532 | 0.489 | 0.541 | 0.023 | 0.520 | 0.530 | 9.7 | 1.00× |
| tebako-python | 5 | 0.768 | 0.751 | 0.782 | 0.012 | 0.767 | 0.768 | 186.0 | 0.69× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.729 | 0.711 | 0.747 | 0.025 | 0.729 | 0.728 | 186.0 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.851 | 1.815 | 1.889 | 0.028 | 1.855 | 1.849 | 16.7 | 1.00× |
| tebako-python | 5 | 3.860 | 3.810 | 3.954 | 0.054 | 3.870 | 3.858 | 185.7 | 0.48× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 3.867 | 3.862 | 3.872 | 0.007 | 3.867 | 3.866 | 185.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.032 | 0.032 | 0.034 | 0.001 | 0.032 | 0.031 | 16.3 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.053 | 0.050 | 0.053 | 0.001 | 0.052 | 0.051 | 12.6 | 1.00× |
| tebako-ruby | 5 | 0.246 | 0.240 | 0.248 | 0.003 | 0.246 | 0.246 | 74.3 | 0.21× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.247 | 0.247 | 0.247 | 0.000 | 0.247 | 0.245 | 74.3 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.231 | 2.223 | 2.236 | 0.006 | 2.229 | 2.231 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.486 | 2.471 | 2.525 | 0.022 | 2.489 | 2.486 | 74.5 | 0.90× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.487 | 2.482 | 2.491 | 0.007 | 2.487 | 2.485 | 74.4 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.732 | 0.689 | 0.796 | 0.040 | 0.742 | 0.731 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.265 | 1.197 | 1.311 | 0.042 | 1.257 | 1.265 | 197.0 | 0.58× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.219 | 1.206 | 1.231 | 0.017 | 1.219 | 1.218 | 196.9 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.203 | 0.203 | 0.207 | 0.002 | 0.204 | 0.202 | 68.0 | — |
| tebako-ruby | 5 | 0.576 | 0.574 | 0.580 | 0.002 | 0.576 | 0.575 | 74.5 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.210 | 0.201 | 0.220 | 0.013 | 0.210 | 0.198 | 68.0 | — |
| tebako-ruby | 2 | 0.572 | 0.572 | 0.572 | 0.000 | 0.572 | 0.571 | 74.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.105 | 0.103 | 0.107 | 0.002 | 0.105 | 0.104 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.156 | 1.152 | 1.160 | 0.004 | 1.156 | 1.155 | 77.3 | 0.09× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.153 | 1.151 | 1.155 | 0.003 | 1.153 | 1.152 | 77.3 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.090 | 0.088 | 0.092 | 0.001 | 0.090 | 0.088 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.270 | 0.269 | 0.274 | 0.002 | 0.271 | 0.269 | 78.1 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.271 | 0.269 | 0.272 | 0.002 | 0.271 | 0.269 | 78.3 | — |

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

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.029 | 0.025 | 0.032 | 0.003 | 0.028 | 0.029 | 37.6 | 1.00× |
| tebako-java | 5 | 0.714 | 0.708 | 0.716 | 0.003 | 0.713 | 0.715 | 182.2 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.707 | 0.707 | 0.707 | 0.001 | 0.707 | 0.710 | 182.2 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 10.051 | 10.002 | 10.089 | 0.031 | 10.049 | 10.058 | 39.1 | 1.00× |
| tebako-java | 5 | 10.760 | 10.729 | 10.788 | 0.022 | 10.759 | 10.770 | 182.1 | 0.93× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.738 | 10.737 | 10.739 | 0.001 | 10.738 | 10.745 | 182.4 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.041 | 0.989 | 1.100 | 0.044 | 1.051 | 1.102 | 47.7 | 1.00× |
| tebako-java | 5 | 1.623 | 1.567 | 1.691 | 0.051 | 1.620 | 1.685 | 207.3 | 0.64× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.637 | 1.635 | 1.638 | 0.002 | 1.637 | 1.701 | 207.7 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.140 | 0.136 | 0.149 | 0.006 | 0.141 | 0.277 | 66.6 | 1.00× |
| tebako-java | 5 | 0.879 | 0.869 | 0.887 | 0.007 | 0.879 | 1.042 | 182.2 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.884 | 0.877 | 0.890 | 0.009 | 0.884 | 1.042 | 182.3 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.157 | 0.150 | 0.168 | 0.006 | 0.158 | 0.376 | 81.4 | 1.00× |
| tebako-java | 5 | 0.834 | 0.829 | 0.848 | 0.008 | 0.837 | 1.064 | 182.3 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.854 | 0.848 | 0.859 | 0.008 | 0.854 | 1.077 | 182.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.011 | 0.011 | 0.011 | 0.000 | 0.011 | 0.009 | 9.5 | 1.00× |
| tebako-python | 5 | 0.316 | 0.313 | 0.317 | 0.002 | 0.316 | 0.314 | 194.5 | 0.03× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.313 | 0.313 | 0.314 | 0.001 | 0.313 | 0.312 | 194.7 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 8.213 | 8.166 | 8.240 | 0.028 | 8.206 | 8.212 | 9.5 | 1.00× |
| tebako-python | 5 | 8.316 | 8.285 | 8.362 | 0.033 | 8.325 | 8.313 | 194.4 | 0.99× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 8.336 | 8.322 | 8.350 | 0.020 | 8.336 | 8.334 | 194.4 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.507 | 0.464 | 0.558 | 0.037 | 0.502 | 0.506 | 10.5 | 1.00× |
| tebako-python | 5 | 0.767 | 0.691 | 0.787 | 0.046 | 0.747 | 0.766 | 194.9 | 0.66× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.736 | 0.692 | 0.779 | 0.061 | 0.736 | 0.734 | 195.0 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.378 | 1.329 | 1.394 | 0.026 | 1.374 | 1.377 | 17.5 | 1.00× |
| tebako-python | 5 | 2.210 | 2.203 | 2.219 | 0.006 | 2.210 | 2.209 | 194.6 | 0.62× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 2.204 | 2.199 | 2.210 | 0.007 | 2.204 | 2.204 | 193.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.025 | 0.023 | 0.025 | 0.001 | 0.024 | 0.023 | 17.4 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.044 | 0.044 | 0.045 | 0.000 | 0.044 | 0.044 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.199 | 0.197 | 0.201 | 0.002 | 0.199 | 0.197 | 82.6 | 0.22× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.198 | 0.197 | 0.198 | 0.001 | 0.198 | 0.196 | 81.0 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.728 | 1.724 | 1.750 | 0.011 | 1.734 | 1.727 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.871 | 1.863 | 1.894 | 0.012 | 1.873 | 1.869 | 82.8 | 0.92× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.886 | 1.885 | 1.887 | 0.002 | 1.886 | 1.884 | 82.7 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.811 | 0.777 | 0.828 | 0.022 | 0.808 | 0.810 | 94.1 | 1.00× |
| tebako-ruby | 5 | 2.059 | 1.268 | 2.499 | 0.446 | 1.987 | 2.057 | 205.1 | 0.39× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.900 | 1.379 | 2.420 | 0.736 | 1.900 | 1.898 | 205.6 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.180 | 0.179 | 0.181 | 0.001 | 0.180 | 0.178 | 74.8 | — |
| tebako-ruby | 5 | 0.431 | 0.429 | 0.435 | 0.002 | 0.431 | 0.430 | 83.0 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.181 | 0.181 | 0.181 | 0.000 | 0.181 | 0.178 | 74.7 | — |
| tebako-ruby | 2 | 0.432 | 0.430 | 0.435 | 0.003 | 0.432 | 0.430 | 80.9 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.078 | 0.078 | 0.080 | 0.001 | 0.079 | 0.077 | 30.8 | 1.00× |
| tebako-ruby | 5 | 0.726 | 0.724 | 0.729 | 0.002 | 0.726 | 0.725 | 85.6 | 0.11× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.731 | 0.730 | 0.732 | 0.001 | 0.731 | 0.730 | 85.4 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.072 | 0.071 | 0.074 | 0.001 | 0.072 | 0.070 | 34.4 | 1.00× |
| tebako-ruby | 5 | 0.214 | 0.211 | 0.217 | 0.002 | 0.214 | 0.212 | 87.4 | 0.34× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.213 | 0.212 | 0.214 | 0.001 | 0.213 | 0.212 | 87.4 | — |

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
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.030 | 0.027 | 0.038 | 0.004 | 0.031 | 0.031 | 35.4 | 1.00× |
| tebako-java | 5 | 0.938 | 0.920 | 0.956 | 0.013 | 0.938 | 0.936 | 174.7 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.962 | 0.961 | 0.963 | 0.001 | 0.962 | 0.960 | 174.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.560 | 7.557 | 7.563 | 0.003 | 7.559 | 7.562 | 37.2 | 1.00× |
| tebako-java | 5 | 8.479 | 8.470 | 8.485 | 0.006 | 8.478 | 8.483 | 174.7 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.482 | 8.482 | 8.483 | 0.001 | 8.482 | 8.489 | 174.8 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.759 | 0.703 | 0.793 | 0.039 | 0.754 | 0.817 | 44.9 | 1.00× |
| tebako-java | 5 | 1.599 | 1.568 | 1.656 | 0.034 | 1.603 | 1.665 | 204.4 | 0.47× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.618 | 1.615 | 1.621 | 0.005 | 1.618 | 1.681 | 204.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.195 | 0.186 | 0.211 | 0.011 | 0.198 | 0.350 | 64.9 | 1.00× |
| tebako-java | 5 | 1.258 | 1.248 | 1.266 | 0.006 | 1.258 | 1.563 | 174.7 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.261 | 1.240 | 1.283 | 0.030 | 1.261 | 1.570 | 174.7 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.164 | 0.161 | 0.165 | 0.002 | 0.164 | 0.360 | 78.6 | 1.00× |
| tebako-java | 5 | 1.103 | 1.087 | 1.216 | 0.054 | 1.120 | 1.313 | 174.7 | 0.15× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.123 | 1.114 | 1.132 | 0.013 | 1.123 | 1.344 | 174.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.053 | 0.052 | 0.053 | 0.000 | 0.053 | 0.052 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.257 | 0.255 | 0.259 | 0.002 | 0.256 | 0.256 | 76.1 | 0.20× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.255 | 0.254 | 0.255 | 0.000 | 0.255 | 0.253 | 76.2 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.237 | 2.226 | 2.249 | 0.010 | 2.236 | 2.236 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.554 | 2.549 | 2.600 | 0.022 | 2.563 | 2.551 | 76.2 | 0.88× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.566 | 2.565 | 2.567 | 0.001 | 2.566 | 2.564 | 76.2 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.684 | 0.661 | 0.755 | 0.037 | 0.698 | 0.684 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.760 | 1.138 | 1.869 | 0.349 | 1.548 | 1.758 | 199.5 | 0.39× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.509 | 1.238 | 1.780 | 0.383 | 1.509 | 1.507 | 199.4 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.223 | 0.219 | 0.224 | 0.002 | 0.222 | 0.221 | 69.4 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.223 | 0.221 | 0.224 | 0.002 | 0.223 | 0.217 | 69.4 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.103 | 0.102 | 0.105 | 0.001 | 0.103 | 0.102 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.238 | 1.235 | 1.240 | 0.002 | 1.238 | 1.236 | 79.1 | 0.08× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.235 | 1.234 | 1.235 | 0.001 | 1.235 | 1.233 | 79.1 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.090 | 0.090 | 0.092 | 0.001 | 0.091 | 0.090 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.282 | 0.280 | 0.284 | 0.002 | 0.281 | 0.280 | 81.6 | 0.32× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.280 | 0.280 | 0.280 | 0.000 | 0.280 | 0.278 | 81.6 | — |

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

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.028 | 0.025 | 0.034 | 0.004 | 0.029 | 0.030 | 37.4 | 1.00× |
| tebako-java | 5 | 1.266 | 1.265 | 1.300 | 0.015 | 1.275 | 1.269 | 175.6 | 0.02× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.273 | 1.270 | 1.276 | 0.004 | 1.273 | 1.274 | 175.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 10.011 | 9.986 | 10.031 | 0.019 | 10.010 | 10.019 | 39.0 | 1.00× |
| tebako-java | 5 | 11.226 | 11.210 | 11.296 | 0.034 | 11.238 | 11.235 | 175.6 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 11.178 | 11.154 | 11.202 | 0.034 | 11.178 | 11.186 | 175.6 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.894 | 0.866 | 0.905 | 0.016 | 0.887 | 0.953 | 47.7 | 1.00× |
| tebako-java | 5 | 2.129 | 2.100 | 2.200 | 0.039 | 2.141 | 2.215 | 209.1 | 0.42× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.080 | 2.034 | 2.126 | 0.065 | 2.080 | 2.161 | 209.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.137 | 0.135 | 0.158 | 0.010 | 0.141 | 0.259 | 69.0 | 1.00× |
| tebako-java | 5 | 1.539 | 1.497 | 1.580 | 0.035 | 1.532 | 1.871 | 175.6 | 0.09× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.545 | 1.545 | 1.546 | 0.001 | 1.545 | 1.889 | 175.6 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.166 | 0.153 | 0.169 | 0.006 | 0.164 | 0.366 | 81.4 | 1.00× |
| tebako-java | 5 | 1.390 | 1.379 | 1.414 | 0.013 | 1.392 | 1.622 | 175.6 | 0.12× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.391 | 1.382 | 1.400 | 0.013 | 1.391 | 1.624 | 175.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.044 | 0.044 | 0.044 | 0.000 | 0.044 | 0.043 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.332 | 0.329 | 0.336 | 0.003 | 0.332 | 0.330 | 79.5 | 0.13× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.334 | 0.333 | 0.334 | 0.001 | 0.334 | 0.333 | 79.9 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.738 | 1.730 | 1.744 | 0.005 | 1.738 | 1.736 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.978 | 1.964 | 2.014 | 0.019 | 1.983 | 1.977 | 79.6 | 0.88× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.981 | 1.967 | 1.995 | 0.019 | 1.981 | 1.979 | 79.9 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.777 | 0.752 | 0.845 | 0.035 | 0.786 | 0.776 | 94.1 | 1.00× |
| tebako-ruby | 5 | 1.353 | 1.325 | 1.748 | 0.203 | 1.485 | 1.352 | 201.8 | 0.57× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.505 | 1.348 | 1.661 | 0.222 | 1.505 | 1.503 | 203.0 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.273 | 0.272 | 0.274 | 0.001 | 0.273 | 0.271 | 71.8 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.272 | 0.272 | 0.272 | 0.000 | 0.272 | 0.270 | 71.7 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.080 | 0.078 | 0.080 | 0.001 | 0.080 | 0.079 | 30.8 | 1.00× |
| tebako-ruby | 5 | 1.665 | 1.660 | 1.668 | 0.003 | 1.664 | 1.664 | 82.2 | 0.05× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.662 | 1.662 | 1.663 | 0.000 | 1.662 | 1.661 | 81.4 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.072 | 0.072 | 0.072 | 0.000 | 0.072 | 0.071 | 34.5 | 1.00× |
| tebako-ruby | 5 | 0.358 | 0.356 | 0.359 | 0.001 | 0.357 | 0.356 | 84.8 | 0.20× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.357 | 0.356 | 0.357 | 0.001 | 0.357 | 0.355 | 84.7 | — |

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
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.062 | 0.049 | 0.138 | 0.036 | 0.074 | 0.036 | 34.0 | 1.00× |
| tebako-java | 5 | 1.332 | 1.228 | 1.476 | 0.093 | 1.334 | 1.150 | 190.7 | 0.05× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.083 | 0.927 | 1.240 | 0.221 | 1.083 | 0.929 | 190.6 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 10.142 | 9.582 | 10.298 | 0.309 | 9.982 | 10.067 | 34.9 | 1.00× |
| tebako-java | 5 | 11.009 | 10.868 | 11.653 | 0.373 | 11.199 | 10.701 | 191.4 | 0.92× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.810 | 10.572 | 11.047 | 0.335 | 10.810 | 10.613 | 191.5 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.865 | 0.824 | 1.015 | 0.075 | 0.899 | 0.875 | 43.8 | 1.00× |
| tebako-java | 5 | 1.520 | 1.431 | 2.048 | 0.249 | 1.608 | 1.433 | 266.2 | 0.57× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.393 | 1.387 | 1.398 | 0.008 | 1.393 | 1.340 | 266.7 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.256 | 0.196 | 0.339 | 0.058 | 0.269 | 0.341 | 61.5 | 1.00× |
| tebako-java | 5 | 1.358 | 1.261 | 1.515 | 0.094 | 1.377 | 1.290 | 216.6 | 0.19× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.216 | 1.173 | 1.259 | 0.061 | 1.216 | 1.267 | 214.7 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.227 | 0.181 | 0.278 | 0.035 | 0.227 | 0.322 | 74.5 | 1.00× |
| tebako-java | 5 | 1.298 | 1.097 | 1.436 | 0.141 | 1.293 | 1.253 | 230.7 | 0.18× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.262 | 1.232 | 1.292 | 0.043 | 1.262 | 1.245 | 231.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.035 | 0.033 | 0.071 | 0.016 | 0.042 | 0.020 | 11.4 | 1.00× |
| tebako-python | 5 | 0.306 | 0.269 | 0.321 | 0.022 | 0.302 | 0.270 | 132.0 | 0.12× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.405 | 0.340 | 0.471 | 0.093 | 0.405 | 0.309 | 132.0 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 10.081 | 9.899 | 12.737 | 1.198 | 10.614 | 10.054 | 11.3 | 1.00× |
| tebako-python | 5 | 12.114 | 11.690 | 14.285 | 1.078 | 12.419 | 12.060 | 132.0 | 0.83× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 11.479 | 11.315 | 11.643 | 0.232 | 11.479 | 11.401 | 132.3 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.617 | 0.593 | 0.706 | 0.046 | 0.628 | 0.609 | 14.5 | 1.00× |
| tebako-python | 5 | 0.464 | 0.445 | 0.498 | 0.021 | 0.466 | 0.448 | 198.7 | 1.33× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.490 | 0.473 | 0.508 | 0.025 | 0.490 | 0.468 | 199.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.852 | 1.811 | 2.120 | 0.124 | 1.912 | 1.838 | 20.5 | 1.00× |
| tebako-python | 5 | 3.688 | 3.632 | 3.856 | 0.111 | 3.731 | 3.656 | 141.5 | 0.50× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 3.931 | 3.915 | 3.947 | 0.022 | 3.931 | 3.908 | 141.2 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.037 | 0.034 | 0.063 | 0.012 | 0.042 | 0.034 | 18.0 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.070 | 0.058 | 0.073 | 0.006 | 0.068 | 0.046 | 12.6 | 1.00× |
| tebako-ruby | 5 | 0.247 | 0.232 | 0.334 | 0.042 | 0.260 | 0.230 | 65.1 | 0.29× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.228 | 0.222 | 0.234 | 0.008 | 0.228 | 0.212 | 64.1 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.474 | 2.427 | 2.623 | 0.082 | 2.495 | 2.452 | 12.7 | 1.00× |
| tebako-ruby | 5 | 2.740 | 2.605 | 3.031 | 0.164 | 2.758 | 2.709 | 64.9 | 0.90× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.674 | 2.528 | 2.819 | 0.206 | 2.674 | 2.644 | 65.0 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.937 | 1.727 | 2.359 | 0.236 | 1.966 | 1.925 | 151.3 | 1.00× |
| tebako-ruby | 5 | 1.293 | 1.169 | 1.751 | 0.239 | 1.379 | 1.263 | 268.4 | 1.50× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.105 | 1.055 | 1.156 | 0.071 | 1.105 | 1.091 | 269.3 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.878 | 0.661 | 1.079 | 0.181 | 0.896 | 0.594 | 68.8 | — |
| tebako-ruby | 5 | 0.420 | 0.393 | 0.439 | 0.020 | 0.415 | 0.371 | 65.0 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.667 | 0.623 | 0.711 | 0.062 | 0.667 | 0.485 | 68.9 | — |
| tebako-ruby | 2 | 0.381 | 0.336 | 0.427 | 0.064 | 0.381 | 0.355 | 66.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.146 | 0.135 | 0.175 | 0.018 | 0.152 | 0.136 | 14.7 | 1.00× |
| tebako-ruby | 5 | 1.293 | 1.209 | 1.431 | 0.092 | 1.303 | 1.274 | 67.3 | 0.11× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.209 | 1.197 | 1.222 | 0.018 | 1.209 | 1.200 | 67.9 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.084 | 0.079 | 0.087 | 0.003 | 0.083 | 0.067 | 19.0 | 1.00× |
| tebako-ruby | 5 | 0.251 | 0.236 | 0.258 | 0.010 | 0.249 | 0.235 | 70.6 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.258 | 0.227 | 0.289 | 0.044 | 0.258 | 0.244 | 69.0 | — |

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
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.229 | 0.207 | 0.368 | 0.067 | 0.259 | 0.233 | 25.3 | 1.00× |
| tebako-java | 5 | 3.418 | 2.866 | 4.059 | 0.480 | 3.373 | 2.843 | 155.4 | 0.07× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.807 | 2.736 | 2.878 | 0.100 | 2.807 | 2.692 | 155.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 23.624 | 19.530 | 28.495 | 3.503 | 23.174 | 23.639 | 25.8 | 1.00× |
| tebako-java | 5 | 27.498 | 22.432 | 30.479 | 2.986 | 26.859 | 26.745 | 156.4 | 0.86× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 26.765 | 26.649 | 26.882 | 0.164 | 26.765 | 26.462 | 156.3 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 2.535 | 2.432 | 2.739 | 0.117 | 2.546 | 2.674 | 35.0 | 1.00× |
| tebako-java | 5 | 4.967 | 4.764 | 5.004 | 0.098 | 4.927 | 4.663 | 230.3 | 0.51× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 4.839 | 4.617 | 5.061 | 0.314 | 4.839 | 4.373 | 230.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.182 | 1.080 | 1.371 | 0.114 | 1.189 | 2.155 | 73.1 | 1.00× |
| tebako-java | 5 | 4.106 | 3.517 | 4.435 | 0.359 | 3.989 | 4.392 | 176.2 | 0.29× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 4.149 | 3.960 | 4.337 | 0.266 | 4.149 | 4.860 | 176.2 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.743 | 0.626 | 0.811 | 0.089 | 0.724 | 1.345 | 63.2 | 1.00× |
| tebako-java | 5 | 3.552 | 3.233 | 4.629 | 0.554 | 3.776 | 3.870 | 166.9 | 0.21× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 3.286 | 3.244 | 3.329 | 0.060 | 3.286 | 3.863 | 166.5 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.077 | 0.072 | 0.094 | 0.010 | 0.082 | 0.068 | 8.8 | 1.00× |
| tebako-python | 5 | 1.179 | 1.057 | 1.808 | 0.305 | 1.271 | 1.064 | 130.4 | 0.06× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.439 | 1.228 | 1.651 | 0.299 | 1.439 | 1.298 | 130.0 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 39.767 | 36.685 | 50.728 | 5.522 | 41.174 | 39.700 | 8.9 | 1.00× |
| tebako-python | 5 | 77.295 | 72.822 | 79.130 | 2.780 | 76.275 | 77.144 | 129.8 | 0.51× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 71.999 | 68.004 | 75.995 | 5.650 | 71.999 | 71.847 | 129.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.410 | 1.265 | 1.604 | 0.121 | 1.420 | 1.397 | 9.8 | 1.00× |
| tebako-python | 5 | 1.879 | 1.835 | 2.062 | 0.090 | 1.907 | 1.835 | 196.0 | 0.75× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 2.029 | 1.979 | 2.078 | 0.070 | 2.029 | 1.989 | 196.0 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 6.431 | 5.458 | 7.395 | 0.816 | 6.564 | 6.421 | 17.6 | 1.00× |
| tebako-python | 5 | 9.454 | 7.433 | 9.801 | 1.046 | 8.874 | 9.419 | 136.8 | 0.68× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 9.417 | 9.090 | 9.745 | 0.464 | 9.417 | 9.351 | 138.3 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.140 | 0.135 | 0.149 | 0.006 | 0.142 | 0.133 | 14.0 | 1.00× |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.162 | 0.156 | 0.210 | 0.023 | 0.174 | 0.153 | 9.6 | 1.00× |
| tebako-ruby | 5 | 0.689 | 0.661 | 0.716 | 0.020 | 0.688 | 0.672 | 59.6 | 0.24× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.878 | 0.733 | 1.023 | 0.205 | 0.878 | 0.776 | 59.5 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 12.185 | 12.039 | 17.220 | 2.249 | 13.217 | 12.158 | 9.7 | 1.00× |
| tebako-ruby | 5 | 6.971 | 6.771 | 8.558 | 0.737 | 7.249 | 6.946 | 59.4 | 1.75× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 7.251 | 6.999 | 7.502 | 0.356 | 7.251 | 7.227 | 59.6 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 4.527 | 4.334 | 4.748 | 0.152 | 4.526 | 4.520 | 74.5 | 1.00× |
| tebako-ruby | 5 | 5.493 | 5.302 | 6.304 | 0.391 | 5.634 | 5.481 | 172.7 | 0.82× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 5.703 | 5.425 | 5.981 | 0.393 | 5.703 | 5.608 | 173.0 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 2.945 | 2.329 | 3.370 | 0.381 | 2.865 | 2.323 | 66.9 | — |
| tebako-ruby | 5 | 1.352 | 1.294 | 1.570 | 0.111 | 1.384 | 1.298 | 59.8 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 2.744 | 2.613 | 2.875 | 0.185 | 2.744 | 2.308 | 66.9 | — |
| tebako-ruby | 2 | 1.316 | 1.185 | 1.447 | 0.185 | 1.316 | 1.262 | 59.6 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.462 | 0.400 | 0.583 | 0.071 | 0.477 | 0.455 | 11.7 | 1.00× |
| tebako-ruby | 5 | 3.137 | 3.130 | 3.582 | 0.202 | 3.269 | 3.124 | 62.1 | 0.15× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 3.106 | 3.097 | 3.115 | 0.013 | 3.106 | 3.092 | 62.0 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.238 | 0.233 | 0.336 | 0.044 | 0.257 | 0.232 | 14.8 | 1.00× |
| tebako-ruby | 5 | 0.777 | 0.664 | 0.822 | 0.061 | 0.762 | 0.756 | 63.4 | 0.31× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.705 | 0.694 | 0.717 | 0.016 | 0.705 | 0.691 | 63.2 | — |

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
Versions: tebako 2.8.94

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.061 | 0.060 | 0.062 | 0.001 | 0.061 | 0.078 | 331.2 | 1.00× |
| tebako-java | 5 | 0.747 | 0.735 | 0.768 | 0.013 | 0.748 | 0.750 | 463.1 | 0.08× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.751 | 0.749 | 0.753 | 0.003 | 0.751 | 0.766 | 463.3 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 11.940 | 11.934 | 14.221 | 0.993 | 12.546 | 11.938 | 331.2 | 1.00× |
| tebako-java | 5 | 12.626 | 12.586 | 14.250 | 0.781 | 13.164 | 12.656 | 463.6 | 0.95× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 13.459 | 13.317 | 13.601 | 0.201 | 13.459 | 13.391 | 463.6 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.652 | 1.635 | 1.773 | 0.058 | 1.670 | 1.781 | 337.4 | 1.00× |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.091 | 1.040 | 1.197 | 0.063 | 1.102 | 1.641 | 349.6 | 1.00× |
| tebako-java | 5 | 1.105 | 1.080 | 1.295 | 0.089 | 1.137 | 1.531 | 477.6 | 0.99× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.102 | 1.093 | 1.110 | 0.012 | 1.102 | 1.469 | 476.4 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.249 | 0.234 | 0.266 | 0.013 | 0.251 | 0.578 | 337.7 | 1.00× |
| tebako-java | 5 | 0.941 | 0.924 | 0.985 | 0.023 | 0.947 | 1.250 | 470.6 | 0.26× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.973 | 0.946 | 1.000 | 0.038 | 0.973 | 1.289 | 470.5 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.146 | 0.142 | 0.161 | 0.008 | 0.148 | 0.141 | 51.5 | 1.00× |
| tebako-ruby | 5 | 0.236 | 0.235 | 0.242 | 0.003 | 0.238 | 0.234 | 68.4 | 0.62× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.241 | 0.238 | 0.244 | 0.004 | 0.241 | 0.234 | 68.5 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.573 | 2.558 | 2.633 | 0.034 | 2.588 | 2.562 | 51.5 | 1.00× |
| tebako-ruby | 5 | 2.680 | 2.668 | 2.793 | 0.052 | 2.700 | 2.688 | 68.4 | 0.96× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.730 | 2.689 | 2.771 | 0.058 | 2.730 | 2.703 | 68.6 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.958 | 2.797 | 2.975 | 0.082 | 2.905 | 2.922 | 117.7 | 1.00× |
| tebako-ruby | 5 | 2.414 | 2.392 | 2.577 | 0.078 | 2.459 | 2.422 | 134.0 | 1.23× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.496 | 2.494 | 2.498 | 0.003 | 2.496 | 2.492 | 134.8 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.862 | 0.753 | 0.941 | 0.080 | 0.847 | 0.719 | 36.3 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.837 | 0.737 | 0.938 | 0.143 | 0.837 | 0.734 | 36.3 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.912 | 2.886 | 2.923 | 0.015 | 2.909 | 2.891 | 53.7 | 1.00× |
| tebako-ruby | 5 | 1.321 | 1.311 | 1.327 | 0.007 | 1.318 | 1.328 | 69.1 | 2.20× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.324 | 1.322 | 1.326 | 0.003 | 1.324 | 1.320 | 69.3 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.201 | 0.197 | 0.209 | 0.005 | 0.201 | 0.188 | 52.9 | 1.00× |
| tebako-ruby | 5 | 0.266 | 0.261 | 0.270 | 0.004 | 0.265 | 0.250 | 69.2 | 0.75× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.263 | 0.262 | 0.265 | 0.002 | 0.263 | 0.266 | 69.2 | — |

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

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
