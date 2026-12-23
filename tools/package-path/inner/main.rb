pkg = ENV['TEBAKO_PACKAGE_PATH'].to_s
out = "PKG=#{pkg}\nVERSION=inner\n"
File.write(ARGV[0], out) if ARGV[0] && !ARGV[0].empty?
print out
