# tebako benchmark report — runtime-on-system-vs-tebako

## linux-gnu-arm64

Runner: ubuntu-24.04-arm · aarch64 · 4 cpus · 15941.4 GiB · image ubuntu24-arm64/20261213.212.1
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.034 | 0.027 | 0.036 | 0.004 | 0.033 | 0.033 | 35.6 | 1.00× |
| tebako-java | 5 | 0.755 | 0.738 | 0.760 | 0.009 | 0.752 | 0.755 | 173.2 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.772 | 0.771 | 0.773 | 0.001 | 0.772 | 0.772 | 173.2 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.565 | 7.561 | 7.566 | 0.002 | 7.564 | 7.570 | 37.2 | 1.00× |
| tebako-java | 5 | 8.289 | 8.285 | 8.298 | 0.005 | 8.290 | 8.294 | 173.2 | 0.91× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.295 | 8.293 | 8.296 | 0.002 | 8.295 | 8.300 | 173.2 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.859 | 0.837 | 0.951 | 0.048 | 0.876 | 0.915 | 44.9 | 1.00× |
| tebako-java | 5 | 1.359 | 1.356 | 1.561 | 0.093 | 1.422 | 1.418 | 200.8 | 0.63× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.552 | 1.539 | 1.565 | 0.019 | 1.552 | 1.597 | 200.8 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.224 | 0.207 | 0.227 | 0.009 | 0.219 | 0.421 | 67.7 | 1.00× |
| tebako-java | 5 | 1.045 | 1.022 | 1.053 | 0.012 | 1.043 | 1.327 | 173.2 | 0.21× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.026 | 1.015 | 1.037 | 0.015 | 1.026 | 1.323 | 173.2 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.169 | 0.162 | 0.187 | 0.011 | 0.174 | 0.353 | 78.7 | 1.00× |
| tebako-java | 5 | 0.894 | 0.883 | 0.916 | 0.012 | 0.897 | 1.075 | 173.2 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.903 | 0.901 | 0.904 | 0.002 | 0.903 | 1.095 | 173.2 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.013 | 0.013 | 0.013 | 0.000 | 0.013 | 0.012 | 8.7 | 1.00× |
| tebako-python | 5 | 0.249 | 0.247 | 0.251 | 0.002 | 0.249 | 0.248 | 190.8 | 0.05× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.255 | 0.255 | 0.255 | 0.000 | 0.255 | 0.253 | 190.8 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 12.131 | 12.094 | 12.144 | 0.021 | 12.127 | 12.131 | 8.7 | 1.00× |
| tebako-python | 5 | 12.537 | 12.503 | 12.569 | 0.027 | 12.540 | 12.535 | 190.9 | 0.97× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 12.534 | 12.534 | 12.534 | 0.000 | 12.534 | 12.533 | 190.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.537 | 0.518 | 0.585 | 0.029 | 0.550 | 0.535 | 9.7 | 1.00× |
| tebako-python | 5 | 0.614 | 0.547 | 0.635 | 0.035 | 0.604 | 0.613 | 190.9 | 0.87× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.612 | 0.572 | 0.652 | 0.056 | 0.612 | 0.611 | 190.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.832 | 1.793 | 1.881 | 0.037 | 1.841 | 1.831 | 16.7 | 1.00× |
| tebako-python | 5 | 1.145 | 1.129 | 1.166 | 0.014 | 1.147 | 1.143 | 190.8 | 1.60× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.145 | 1.141 | 1.149 | 0.006 | 1.145 | 1.143 | 190.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.030 | 0.030 | 0.032 | 0.001 | 0.030 | 0.029 | 16.4 | 1.00× |
| tebako-python | 5 | 0.363 | 0.362 | 0.370 | 0.003 | 0.365 | 0.362 | 190.8 | 0.08× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.375 | 0.372 | 0.378 | 0.004 | 0.375 | 0.374 | 190.8 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.055 | 0.053 | 0.057 | 0.002 | 0.054 | 0.054 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.254 | 0.251 | 0.256 | 0.002 | 0.254 | 0.253 | 74.3 | 0.22× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.254 | 0.252 | 0.256 | 0.002 | 0.254 | 0.252 | 74.5 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.248 | 2.243 | 2.251 | 0.003 | 2.247 | 2.246 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.489 | 2.480 | 2.513 | 0.013 | 2.492 | 2.487 | 74.6 | 0.90× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.488 | 2.487 | 2.490 | 0.002 | 2.488 | 2.487 | 74.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.791 | 0.731 | 0.843 | 0.041 | 0.790 | 0.789 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.294 | 1.240 | 1.369 | 0.046 | 1.300 | 1.294 | 197.0 | 0.61× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.290 | 1.285 | 1.295 | 0.007 | 1.290 | 1.289 | 197.2 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.205 | 0.203 | 0.214 | 0.005 | 0.207 | 0.204 | 68.1 | — |
| tebako-ruby | 5 | 0.579 | 0.572 | 0.587 | 0.006 | 0.579 | 0.579 | 74.6 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.221 | 0.205 | 0.237 | 0.022 | 0.221 | 0.203 | 68.1 | — |
| tebako-ruby | 2 | 0.576 | 0.575 | 0.576 | 0.001 | 0.576 | 0.575 | 74.5 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.111 | 0.107 | 0.112 | 0.002 | 0.110 | 0.111 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.164 | 1.161 | 1.171 | 0.004 | 1.165 | 1.162 | 77.3 | 0.10× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.161 | 1.159 | 1.162 | 0.002 | 1.161 | 1.160 | 77.3 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.090 | 0.089 | 0.090 | 0.001 | 0.090 | 0.088 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.274 | 0.272 | 0.274 | 0.001 | 0.273 | 0.272 | 78.2 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.277 | 0.276 | 0.278 | 0.001 | 0.277 | 0.276 | 78.3 | — |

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

Runner: ubuntu-24.04 · x86_64 · 4 cpus · 15701.6 GiB · image ubuntu24/20261129.29.1
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.028 | 0.026 | 0.032 | 0.002 | 0.028 | 0.029 | 37.0 | 1.00× |
| tebako-java | 5 | 0.701 | 0.696 | 0.703 | 0.003 | 0.700 | 0.701 | 182.2 | 0.04× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.695 | 0.694 | 0.697 | 0.002 | 0.695 | 0.698 | 182.3 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 10.046 | 10.005 | 10.058 | 0.021 | 10.040 | 10.047 | 39.0 | 1.00× |
| tebako-java | 5 | 10.679 | 10.664 | 10.748 | 0.034 | 10.695 | 10.685 | 181.9 | 0.94× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.699 | 10.684 | 10.714 | 0.021 | 10.699 | 10.708 | 182.1 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.897 | 0.833 | 0.915 | 0.036 | 0.882 | 0.947 | 47.7 | 1.00× |
| tebako-java | 5 | 1.471 | 1.441 | 1.529 | 0.034 | 1.476 | 1.544 | 208.0 | 0.61× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.503 | 1.457 | 1.550 | 0.066 | 1.503 | 1.582 | 208.2 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.139 | 0.132 | 0.156 | 0.010 | 0.142 | 0.248 | 69.3 | 1.00× |
| tebako-java | 5 | 0.850 | 0.840 | 0.865 | 0.009 | 0.852 | 1.027 | 182.3 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.869 | 0.860 | 0.878 | 0.013 | 0.869 | 1.024 | 181.8 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.157 | 0.148 | 0.157 | 0.005 | 0.153 | 0.358 | 81.4 | 1.00× |
| tebako-java | 5 | 0.814 | 0.812 | 0.815 | 0.001 | 0.814 | 1.044 | 182.2 | 0.19× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.821 | 0.812 | 0.829 | 0.012 | 0.821 | 1.044 | 182.3 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.011 | 0.011 | 0.011 | 0.000 | 0.011 | 0.009 | 9.5 | 1.00× |
| tebako-python | 5 | 0.296 | 0.291 | 0.297 | 0.003 | 0.295 | 0.295 | 207.3 | 0.04× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.290 | 0.288 | 0.291 | 0.002 | 0.290 | 0.288 | 207.3 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 8.146 | 8.131 | 8.168 | 0.014 | 8.149 | 8.144 | 9.6 | 1.00× |
| tebako-python | 5 | 8.242 | 8.224 | 8.274 | 0.021 | 8.249 | 8.240 | 207.4 | 0.99× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 8.252 | 8.242 | 8.262 | 0.014 | 8.252 | 8.249 | 207.4 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.432 | 0.403 | 0.450 | 0.018 | 0.428 | 0.431 | 10.5 | 1.00× |
| tebako-python | 5 | 0.707 | 0.655 | 0.744 | 0.038 | 0.703 | 0.705 | 207.8 | 0.61× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.746 | 0.695 | 0.797 | 0.072 | 0.746 | 0.745 | 207.8 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.225 | 1.213 | 1.241 | 0.010 | 1.226 | 1.223 | 17.5 | 1.00× |
| tebako-python | 5 | 0.913 | 0.906 | 0.923 | 0.006 | 0.913 | 0.911 | 207.4 | 1.34× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.915 | 0.910 | 0.919 | 0.006 | 0.915 | 0.914 | 207.2 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.025 | 0.025 | 0.026 | 0.000 | 0.025 | 0.025 | 17.4 | 1.00× |
| tebako-python | 5 | 0.400 | 0.393 | 0.400 | 0.003 | 0.398 | 0.399 | 207.4 | 0.06× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.398 | 0.394 | 0.402 | 0.005 | 0.398 | 0.397 | 207.2 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.042 | 0.042 | 0.042 | 0.000 | 0.042 | 0.041 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.186 | 0.184 | 0.194 | 0.004 | 0.188 | 0.186 | 82.4 | 0.23× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.184 | 0.184 | 0.184 | 0.000 | 0.184 | 0.183 | 82.7 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.721 | 1.707 | 1.732 | 0.009 | 1.720 | 1.719 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.853 | 1.851 | 1.882 | 0.013 | 1.858 | 1.852 | 82.7 | 0.93× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.855 | 1.851 | 1.858 | 0.005 | 1.855 | 1.853 | 82.7 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.726 | 0.721 | 0.731 | 0.004 | 0.726 | 0.724 | 94.1 | 1.00× |
| tebako-ruby | 5 | 1.696 | 1.176 | 1.821 | 0.330 | 1.541 | 1.695 | 205.1 | 0.43× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.557 | 1.309 | 1.804 | 0.350 | 1.557 | 1.555 | 205.4 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.176 | 0.176 | 0.178 | 0.001 | 0.176 | 0.175 | 75.1 | — |
| tebako-ruby | 5 | 0.427 | 0.423 | 0.429 | 0.003 | 0.427 | 0.425 | 82.7 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.173 | 0.171 | 0.175 | 0.003 | 0.173 | 0.172 | 75.0 | — |
| tebako-ruby | 2 | 0.421 | 0.421 | 0.422 | 0.001 | 0.421 | 0.420 | 82.6 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.078 | 0.076 | 0.078 | 0.001 | 0.077 | 0.076 | 30.8 | 1.00× |
| tebako-ruby | 5 | 0.714 | 0.713 | 0.723 | 0.004 | 0.716 | 0.713 | 85.6 | 0.11× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.715 | 0.713 | 0.717 | 0.003 | 0.715 | 0.713 | 85.6 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.069 | 0.067 | 0.070 | 0.001 | 0.068 | 0.068 | 34.5 | 1.00× |
| tebako-ruby | 5 | 0.208 | 0.203 | 0.210 | 0.003 | 0.207 | 0.208 | 87.3 | 0.33× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.201 | 0.201 | 0.201 | 0.000 | 0.201 | 0.200 | 87.3 | — |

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
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.031 | 0.028 | 0.032 | 0.002 | 0.030 | 0.030 | 35.8 | 1.00× |
| tebako-java | 5 | 0.948 | 0.911 | 0.962 | 0.019 | 0.943 | 0.946 | 174.7 | 0.03× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.966 | 0.957 | 0.975 | 0.013 | 0.966 | 0.968 | 174.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 7.558 | 7.553 | 7.785 | 0.099 | 7.617 | 7.561 | 37.2 | 1.00× |
| tebako-java | 5 | 8.475 | 8.472 | 8.489 | 0.007 | 8.479 | 8.482 | 174.7 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 8.477 | 8.468 | 8.486 | 0.013 | 8.477 | 8.483 | 174.7 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.814 | 0.792 | 0.838 | 0.019 | 0.813 | 0.872 | 44.7 | 1.00× |
| tebako-java | 5 | 1.674 | 1.656 | 1.682 | 0.012 | 1.670 | 1.728 | 204.4 | 0.49× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.695 | 1.691 | 1.699 | 0.006 | 1.695 | 1.742 | 204.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.201 | 0.189 | 0.204 | 0.006 | 0.199 | 0.378 | 65.3 | 1.00× |
| tebako-java | 5 | 1.240 | 1.235 | 1.265 | 0.013 | 1.247 | 1.574 | 174.7 | 0.16× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.273 | 1.266 | 1.281 | 0.010 | 1.273 | 1.602 | 174.7 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.160 | 0.155 | 0.171 | 0.007 | 0.162 | 0.361 | 78.7 | 1.00× |
| tebako-java | 5 | 1.105 | 1.074 | 1.111 | 0.015 | 1.100 | 1.313 | 174.7 | 0.14× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.101 | 1.091 | 1.112 | 0.015 | 1.101 | 1.330 | 174.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.053 | 0.051 | 0.053 | 0.001 | 0.052 | 0.051 | 12.4 | 1.00× |
| tebako-ruby | 5 | 0.255 | 0.251 | 0.255 | 0.002 | 0.253 | 0.254 | 76.2 | 0.21× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.254 | 0.249 | 0.259 | 0.008 | 0.254 | 0.253 | 76.2 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.244 | 2.230 | 2.295 | 0.026 | 2.249 | 2.243 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.567 | 2.549 | 2.643 | 0.036 | 2.580 | 2.565 | 76.2 | 0.87× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.560 | 2.558 | 2.562 | 0.003 | 2.560 | 2.558 | 76.3 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.613 | 0.603 | 0.631 | 0.011 | 0.614 | 0.612 | 78.4 | 1.00× |
| tebako-ruby | 5 | 1.674 | 1.199 | 1.740 | 0.221 | 1.589 | 1.673 | 199.5 | 0.37× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.475 | 1.179 | 1.770 | 0.417 | 1.475 | 1.473 | 199.4 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.217 | 0.217 | 0.219 | 0.001 | 0.218 | 0.217 | 69.6 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.294 | 0.219 | 0.370 | 0.106 | 0.294 | 0.219 | 69.7 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.101 | 0.098 | 0.105 | 0.002 | 0.101 | 0.099 | 15.2 | 1.00× |
| tebako-ruby | 5 | 1.234 | 1.230 | 1.241 | 0.004 | 1.235 | 1.233 | 79.1 | 0.08× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.235 | 1.234 | 1.236 | 0.001 | 1.235 | 1.234 | 79.1 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.084 | 0.084 | 0.086 | 0.001 | 0.084 | 0.082 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.273 | 0.271 | 0.274 | 0.001 | 0.273 | 0.272 | 81.5 | 0.31× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.274 | 0.273 | 0.274 | 0.000 | 0.274 | 0.273 | 81.6 | — |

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
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.025 | 0.024 | 0.030 | 0.003 | 0.026 | 0.027 | 36.8 | 1.00× |
| tebako-java | 5 | 1.246 | 1.234 | 1.266 | 0.013 | 1.246 | 1.249 | 175.6 | 0.02× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.247 | 1.245 | 1.249 | 0.003 | 1.247 | 1.251 | 175.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 10.030 | 9.994 | 10.067 | 0.028 | 10.028 | 10.033 | 39.1 | 1.00× |
| tebako-java | 5 | 11.222 | 11.185 | 11.254 | 0.029 | 11.222 | 11.220 | 175.6 | 0.89× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 11.183 | 11.132 | 11.233 | 0.071 | 11.183 | 11.191 | 175.6 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.914 | 0.848 | 1.045 | 0.085 | 0.939 | 0.964 | 48.7 | 1.00× |
| tebako-java | 5 | 2.114 | 2.048 | 2.156 | 0.041 | 2.110 | 2.185 | 209.2 | 0.43× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.026 | 2.000 | 2.053 | 0.038 | 2.026 | 2.090 | 209.3 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.142 | 0.136 | 0.163 | 0.011 | 0.144 | 0.275 | 65.5 | 1.00× |
| tebako-java | 5 | 1.568 | 1.527 | 1.625 | 0.043 | 1.572 | 1.936 | 175.6 | 0.09× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.544 | 1.529 | 1.558 | 0.020 | 1.544 | 1.857 | 175.6 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.152 | 0.147 | 0.161 | 0.005 | 0.153 | 0.349 | 81.6 | 1.00× |
| tebako-java | 5 | 1.390 | 1.384 | 1.407 | 0.009 | 1.392 | 1.630 | 175.6 | 0.11× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.398 | 1.382 | 1.413 | 0.022 | 1.398 | 1.626 | 175.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.044 | 0.042 | 0.044 | 0.001 | 0.043 | 0.042 | 28.1 | 1.00× |
| tebako-ruby | 5 | 0.325 | 0.324 | 0.326 | 0.001 | 0.325 | 0.325 | 79.5 | 0.14× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.324 | 0.323 | 0.325 | 0.001 | 0.324 | 0.323 | 79.6 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.734 | 1.724 | 1.740 | 0.007 | 1.732 | 1.732 | 28.3 | 1.00× |
| tebako-ruby | 5 | 1.970 | 1.947 | 2.015 | 0.025 | 1.976 | 1.969 | 79.6 | 0.88× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.967 | 1.967 | 1.967 | 0.000 | 1.967 | 1.965 | 79.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.748 | 0.737 | 0.760 | 0.011 | 0.749 | 0.748 | 94.2 | 1.00× |
| tebako-ruby | 5 | 1.341 | 1.308 | 1.602 | 0.147 | 1.431 | 1.340 | 201.9 | 0.56× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.334 | 1.328 | 1.341 | 0.009 | 1.334 | 1.333 | 202.0 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.258 | 0.257 | 0.260 | 0.001 | 0.259 | 0.258 | 71.8 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.264 | 0.259 | 0.269 | 0.007 | 0.264 | 0.263 | 71.7 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.078 | 0.077 | 0.080 | 0.001 | 0.079 | 0.077 | 30.9 | 1.00× |
| tebako-ruby | 5 | 1.645 | 1.643 | 1.648 | 0.002 | 1.645 | 1.644 | 82.7 | 0.05× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.646 | 1.645 | 1.648 | 0.002 | 1.646 | 1.645 | 81.5 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.071 | 0.071 | 0.072 | 0.000 | 0.071 | 0.070 | 34.4 | 1.00× |
| tebako-ruby | 5 | 0.352 | 0.349 | 0.353 | 0.002 | 0.352 | 0.351 | 84.6 | 0.20× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.353 | 0.348 | 0.357 | 0.007 | 0.353 | 0.350 | 84.8 | — |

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
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.049 | 0.029 | 0.052 | 0.010 | 0.043 | 0.026 | 34.0 | 1.00× |
| tebako-java | 5 | 1.030 | 0.950 | 1.082 | 0.051 | 1.029 | 0.883 | 190.6 | 0.05× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.879 | 0.865 | 0.894 | 0.020 | 0.879 | 0.784 | 190.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 9.090 | 9.052 | 9.174 | 0.054 | 9.114 | 9.084 | 34.9 | 1.00× |
| tebako-java | 5 | 10.109 | 9.956 | 10.142 | 0.074 | 10.075 | 9.946 | 191.5 | 0.90× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 10.033 | 9.974 | 10.092 | 0.083 | 10.033 | 9.917 | 191.5 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.853 | 0.827 | 0.905 | 0.033 | 0.861 | 0.870 | 43.7 | 1.00× |
| tebako-java | 5 | 1.355 | 1.292 | 1.455 | 0.064 | 1.366 | 1.299 | 266.4 | 0.63× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.290 | 1.284 | 1.296 | 0.008 | 1.290 | 1.255 | 266.5 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.237 | 0.197 | 0.255 | 0.024 | 0.229 | 0.298 | 60.3 | 1.00× |
| tebako-java | 5 | 1.126 | 1.088 | 1.213 | 0.046 | 1.135 | 1.152 | 215.4 | 0.21× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.075 | 1.039 | 1.111 | 0.052 | 1.075 | 1.144 | 216.3 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.197 | 0.144 | 0.259 | 0.043 | 0.197 | 0.242 | 73.7 | 1.00× |
| tebako-java | 5 | 1.077 | 1.045 | 1.111 | 0.027 | 1.075 | 1.028 | 229.8 | 0.18× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.054 | 1.032 | 1.075 | 0.030 | 1.054 | 1.045 | 230.0 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.019 | 0.018 | 0.048 | 0.013 | 0.027 | 0.017 | 11.2 | 1.00× |
| tebako-python | 5 | 0.378 | 0.359 | 0.449 | 0.036 | 0.392 | 0.352 | 135.2 | 0.05× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.443 | 0.438 | 0.448 | 0.007 | 0.443 | 0.416 | 134.8 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 8.760 | 8.678 | 9.459 | 0.320 | 8.910 | 8.731 | 11.5 | 1.00× |
| tebako-python | 5 | 12.812 | 12.770 | 13.039 | 0.110 | 12.846 | 12.797 | 133.3 | 0.68× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 12.903 | 12.896 | 12.910 | 0.010 | 12.903 | 12.861 | 133.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.654 | 0.601 | 0.712 | 0.047 | 0.657 | 0.641 | 14.6 | 1.00× |
| tebako-python | 5 | 0.599 | 0.537 | 0.627 | 0.037 | 0.584 | 0.569 | 201.5 | 1.09× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.663 | 0.659 | 0.666 | 0.005 | 0.663 | 0.632 | 200.3 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.697 | 1.651 | 1.733 | 0.034 | 1.688 | 1.688 | 20.3 | 1.00× |
| tebako-python | 5 | 1.025 | 1.015 | 1.037 | 0.009 | 1.027 | 1.005 | 144.8 | 1.66× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.090 | 1.079 | 1.101 | 0.015 | 1.090 | 1.075 | 143.9 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.039 | 0.031 | 0.068 | 0.015 | 0.043 | 0.030 | 18.1 | 1.00× |
| tebako-python | 5 | 0.432 | 0.404 | 0.463 | 0.022 | 0.431 | 0.407 | 145.5 | 0.09× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 0.543 | 0.529 | 0.557 | 0.020 | 0.543 | 0.514 | 146.7 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.054 | 0.036 | 0.064 | 0.012 | 0.053 | 0.037 | 12.5 | 1.00× |
| tebako-ruby | 5 | 0.211 | 0.198 | 0.506 | 0.133 | 0.269 | 0.194 | 66.2 | 0.26× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.207 | 0.207 | 0.208 | 0.001 | 0.207 | 0.191 | 65.7 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.235 | 2.200 | 2.253 | 0.024 | 2.228 | 2.233 | 12.6 | 1.00× |
| tebako-ruby | 5 | 2.462 | 2.411 | 2.481 | 0.029 | 2.456 | 2.433 | 66.4 | 0.91× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.454 | 2.417 | 2.492 | 0.053 | 2.454 | 2.430 | 65.7 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 1.584 | 1.524 | 1.652 | 0.049 | 1.577 | 1.562 | 149.2 | 1.00× |
| tebako-ruby | 5 | 0.936 | 0.888 | 1.105 | 0.086 | 0.965 | 0.916 | 269.3 | 1.69× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.026 | 0.974 | 1.078 | 0.073 | 1.026 | 1.006 | 267.6 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.679 | 0.517 | 0.928 | 0.167 | 0.688 | 0.440 | 68.8 | — |
| tebako-ruby | 5 | 0.325 | 0.306 | 0.362 | 0.021 | 0.330 | 0.292 | 66.2 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.752 | 0.752 | 0.752 | 0.000 | 0.752 | 0.445 | 68.9 | — |
| tebako-ruby | 2 | 0.324 | 0.320 | 0.328 | 0.006 | 0.324 | 0.302 | 67.4 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.143 | 0.122 | 0.150 | 0.012 | 0.137 | 0.119 | 14.9 | 1.00× |
| tebako-ruby | 5 | 1.142 | 1.137 | 1.180 | 0.018 | 1.149 | 1.126 | 67.2 | 0.13× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.209 | 1.207 | 1.211 | 0.003 | 1.209 | 1.194 | 66.9 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.065 | 0.060 | 0.086 | 0.011 | 0.070 | 0.059 | 18.9 | 1.00× |
| tebako-ruby | 5 | 0.227 | 0.222 | 0.229 | 0.002 | 0.227 | 0.209 | 70.6 | 0.29× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.221 | 0.220 | 0.223 | 0.002 | 0.221 | 0.209 | 71.2 | — |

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
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.174 | 0.166 | 0.216 | 0.020 | 0.185 | 0.185 | 25.3 | 1.00× |
| tebako-java | 5 | 2.374 | 2.005 | 3.181 | 0.432 | 2.485 | 2.210 | 155.4 | 0.07× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 2.480 | 2.143 | 2.817 | 0.477 | 2.480 | 2.193 | 155.7 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 18.991 | 18.748 | 19.764 | 0.397 | 19.108 | 19.004 | 25.8 | 1.00× |
| tebako-java | 5 | 22.063 | 21.699 | 23.532 | 0.738 | 22.246 | 21.590 | 156.1 | 0.86× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 21.515 | 21.343 | 21.686 | 0.242 | 21.515 | 21.213 | 156.1 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 2.362 | 2.312 | 2.638 | 0.130 | 2.412 | 2.516 | 34.6 | 1.00× |
| tebako-java | 5 | 4.600 | 4.349 | 5.326 | 0.382 | 4.672 | 4.490 | 230.3 | 0.51× |

### java-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 4.544 | 4.142 | 4.947 | 0.569 | 4.544 | 4.424 | 230.4 | — |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.992 | 0.906 | 1.585 | 0.275 | 1.117 | 1.769 | 69.4 | 1.00× |
| tebako-java | 5 | 3.785 | 3.646 | 4.499 | 0.365 | 3.951 | 4.234 | 176.2 | 0.26× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 3.737 | 3.616 | 3.859 | 0.172 | 3.737 | 4.087 | 176.3 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.509 | 0.472 | 0.848 | 0.155 | 0.578 | 1.025 | 63.6 | 1.00× |
| tebako-java | 5 | 2.915 | 2.689 | 3.266 | 0.242 | 2.916 | 3.036 | 169.6 | 0.17× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 3.581 | 3.102 | 4.059 | 0.677 | 3.581 | 3.038 | 167.5 | — |

### python-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.066 | 0.062 | 0.075 | 0.005 | 0.067 | 0.055 | 8.8 | 1.00× |
| tebako-python | 5 | 1.351 | 1.285 | 1.693 | 0.171 | 1.434 | 1.318 | 129.2 | 0.05× |

### python-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.459 | 1.432 | 1.485 | 0.038 | 1.459 | 1.388 | 128.7 | — |

### python-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 32.160 | 29.478 | 40.375 | 4.270 | 33.237 | 30.994 | 8.9 | 1.00× |
| tebako-python | 5 | 35.379 | 30.597 | 42.264 | 4.839 | 35.166 | 35.312 | 128.7 | 0.91× |

### python-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 37.364 | 36.576 | 38.151 | 1.114 | 37.364 | 37.250 | 128.8 | — |

### python-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 1.516 | 1.463 | 1.865 | 0.172 | 1.596 | 1.512 | 9.9 | 1.00× |
| tebako-python | 5 | 2.345 | 2.216 | 2.415 | 0.085 | 2.329 | 2.297 | 194.9 | 0.65× |

### python-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 2.453 | 2.328 | 2.578 | 0.176 | 2.453 | 2.387 | 194.9 | — |

### python-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 6.618 | 6.304 | 6.862 | 0.227 | 6.554 | 6.598 | 17.7 | 1.00× |
| tebako-python | 5 | 3.615 | 3.487 | 3.845 | 0.151 | 3.639 | 3.558 | 136.2 | 1.83× |

### python-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 3.824 | 3.640 | 4.009 | 0.261 | 3.824 | 3.757 | 135.8 | — |

### python-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-python | 5 | 0.106 | 0.101 | 0.113 | 0.005 | 0.106 | 0.097 | 14.0 | 1.00× |
| tebako-python | 5 | 1.411 | 1.401 | 1.522 | 0.050 | 1.435 | 1.377 | 138.0 | 0.08× |

### python-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-python | 2 | 1.764 | 1.630 | 1.898 | 0.190 | 1.764 | 1.706 | 142.2 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.172 | 0.148 | 0.204 | 0.022 | 0.174 | 0.166 | 9.8 | 1.00× |
| tebako-ruby | 5 | 0.644 | 0.562 | 0.695 | 0.049 | 0.633 | 0.602 | 59.6 | 0.27× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.569 | 0.565 | 0.574 | 0.006 | 0.569 | 0.557 | 59.4 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 10.008 | 10.000 | 10.339 | 0.146 | 10.089 | 9.988 | 9.5 | 1.00× |
| tebako-ruby | 5 | 5.881 | 5.560 | 5.990 | 0.183 | 5.802 | 5.862 | 59.5 | 1.70× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 6.263 | 6.108 | 6.419 | 0.220 | 6.263 | 6.237 | 59.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 4.348 | 4.244 | 4.411 | 0.064 | 4.339 | 4.338 | 74.5 | 1.00× |
| tebako-ruby | 5 | 5.183 | 5.019 | 6.831 | 0.756 | 5.490 | 5.166 | 172.7 | 0.84× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 5.144 | 5.130 | 5.158 | 0.020 | 5.144 | 5.117 | 173.0 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 2.237 | 2.098 | 3.594 | 0.619 | 2.534 | 2.011 | 66.9 | — |
| tebako-ruby | 5 | 1.034 | 0.957 | 1.150 | 0.076 | 1.049 | 0.960 | 60.0 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 2.347 | 2.190 | 2.505 | 0.223 | 2.347 | 1.974 | 67.0 | — |
| tebako-ruby | 2 | 1.073 | 1.067 | 1.078 | 0.008 | 1.073 | 1.005 | 59.9 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.389 | 0.354 | 0.467 | 0.046 | 0.405 | 0.384 | 11.8 | 1.00× |
| tebako-ruby | 5 | 2.562 | 2.533 | 2.924 | 0.165 | 2.632 | 2.547 | 62.0 | 0.15× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.690 | 2.618 | 2.763 | 0.102 | 2.690 | 2.673 | 62.0 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.225 | 0.185 | 0.281 | 0.036 | 0.228 | 0.221 | 14.7 | 1.00× |
| tebako-ruby | 5 | 0.607 | 0.581 | 0.799 | 0.092 | 0.638 | 0.594 | 63.4 | 0.37× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.660 | 0.629 | 0.690 | 0.043 | 0.660 | 0.644 | 63.2 | — |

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
Versions: tebako 2.8.105

### java-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.079 | 0.071 | 0.084 | 0.005 | 0.078 | 0.078 | 330.8 | 1.00× |
| tebako-java | 5 | 0.875 | 0.849 | 0.953 | 0.040 | 0.885 | 0.891 | 463.3 | 0.09× |

### java-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 0.867 | 0.865 | 0.869 | 0.003 | 0.867 | 0.875 | 463.4 | — |

### java-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 12.854 | 12.707 | 14.882 | 0.948 | 13.416 | 12.812 | 331.3 | 1.00× |
| tebako-java | 5 | 13.583 | 13.289 | 14.530 | 0.503 | 13.822 | 13.531 | 463.5 | 0.95× |

### java-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 14.814 | 14.708 | 14.921 | 0.150 | 14.814 | 14.727 | 463.3 | — |

### java-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 2.190 | 2.088 | 2.274 | 0.066 | 2.185 | 2.344 | 337.3 | 1.00× |

### java-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 1.122 | 1.084 | 1.136 | 0.021 | 1.118 | 1.703 | 349.7 | 1.00× |
| tebako-java | 5 | 1.187 | 1.174 | 1.226 | 0.024 | 1.196 | 1.672 | 475.6 | 0.95× |

### java-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.224 | 1.185 | 1.264 | 0.056 | 1.224 | 1.664 | 477.0 | — |

### java-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-java | 5 | 0.339 | 0.314 | 0.378 | 0.024 | 0.341 | 0.766 | 338.4 | 1.00× |
| tebako-java | 5 | 1.193 | 1.150 | 1.236 | 0.030 | 1.193 | 1.609 | 470.8 | 0.28× |

### java-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-java | 2 | 1.117 | 1.069 | 1.166 | 0.069 | 1.117 | 1.383 | 470.6 | — |

### ruby-boot — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.194 | 0.179 | 0.198 | 0.007 | 0.190 | 0.188 | 51.5 | 1.00× |
| tebako-ruby | 5 | 0.284 | 0.268 | 0.291 | 0.009 | 0.281 | 0.281 | 68.3 | 0.68× |

### ruby-boot — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.297 | 0.296 | 0.297 | 0.000 | 0.297 | 0.289 | 68.5 | — |

### ruby-fib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 2.756 | 2.699 | 2.784 | 0.032 | 2.751 | 2.750 | 51.5 | 1.00× |
| tebako-ruby | 5 | 2.916 | 2.813 | 2.986 | 0.069 | 2.908 | 2.891 | 68.4 | 0.95× |

### ruby-fib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 2.834 | 2.830 | 2.838 | 0.005 | 2.834 | 2.812 | 68.5 | — |

### ruby-ioread — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 4.228 | 4.048 | 4.397 | 0.137 | 4.201 | 4.188 | 117.7 | 1.00× |
| tebako-ruby | 5 | 3.364 | 3.215 | 3.435 | 0.098 | 3.324 | 3.375 | 134.6 | 1.26× |

### ruby-ioread — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 3.345 | 3.342 | 3.349 | 0.005 | 3.345 | 3.312 | 134.5 | — |

### ruby-spawn — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 5 | 0.998 | 0.822 | 1.009 | 0.079 | 0.962 | 0.828 | 36.4 | — |

### ruby-spawn — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| extract-ruby | 2 | 0.921 | 0.875 | 0.967 | 0.065 | 0.921 | 0.836 | 36.4 | — |

### ruby-statloop — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 3.163 | 3.127 | 3.208 | 0.038 | 3.164 | 3.156 | 53.7 | 1.00× |
| tebako-ruby | 5 | 1.429 | 1.394 | 1.453 | 0.023 | 1.426 | 1.406 | 68.9 | 2.21× |

### ruby-statloop — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 1.404 | 1.394 | 1.415 | 0.015 | 1.404 | 1.383 | 69.3 | — |

### ruby-stdlib — warm

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| on-system-ruby | 5 | 0.237 | 0.221 | 0.253 | 0.013 | 0.240 | 0.250 | 53.0 | 1.00× |
| tebako-ruby | 5 | 0.309 | 0.280 | 0.322 | 0.018 | 0.302 | 0.312 | 69.2 | 0.76× |

### ruby-stdlib — cold (install/first-boot)

| target | n | median s | min s | max s | stdev s | mean s | cpu median s | peak RSS MiB | vs on-system |
|--------|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| tebako-ruby | 2 | 0.312 | 0.302 | 0.322 | 0.014 | 0.312 | 0.305 | 69.4 | — |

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

Runner metadata: linux-gnu-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.4 GiB; linux-gnu-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; linux-musl-arm64 = ubuntu-24.04-arm / aarch64 / 4 cpus / 15941.5 GiB; linux-musl-x86_64 = ubuntu-24.04 / x86_64 / 4 cpus / 15701.6 GiB; macos-arm64 = macos-15 / aarch64 / 3 cpus / 7168.0 GiB; macos-x86_64 = macos-15-intel / x86_64 / 4 cpus / 14336.0 GiB; windows-ucrt64 = windows-latest / x86_64 / 4 cpus / 16378.7 GiB;

GitHub-hosted runners are shared, multi-tenant machines; treat differences under ~10% as noise and read min alongside median — min is the cross-noise-comparable figure (noise inflates, never deflates).

Version skew: the old world is frozen at the packed-mn tag's metanorma-cli while the v2 payload is current — compare ratios, not absolutes. Numbers across image formats are never mixed.

Peak RSS is file-backed-inclusive: mmap'd image pages are reclaimable under memory pressure, so a tebako arm's RSS delta overstates its real memory cost.

Method notes:

- Cold method: each cold iteration wipes the arm's caches before the measured run. For the tebako runtime arms the wipe covers the bench store and the per-target tempdir, so the measured run pays the driver's first mount and cache rebuild — the one-time, user-visible first-boot cost. The runtime pair's own download and verification happen at acquisition, outside the measured span.
- Teardown is not a separate workload: a no-op run's wall clock is boot+teardown by construction, and teardown is ≈free by design — the in-process VFS dies with the process; a measured exit that ever shows a tail is a regression signal.
- On-system arms report no cold numbers: the toolchain's provisioning time is not tebako's comparison.
