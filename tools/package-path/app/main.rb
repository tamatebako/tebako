require 'rbconfig'

VERSION = 'v1'

def field(text, key)
  text.lines.map(&:chomp).reverse.find { |l| l.start_with?("#{key}=") }&.split('=', 2)&.last
end

case ARGV[0]
when '--child-env'
  cmd = if RbConfig::CONFIG['host_os'] =~ /mswin|mingw|msys/i
          ['cmd', '/c', 'echo %TEBAKO_PACKAGE_PATH%']
        else
          ['sh', '-c', 'printf %s "$TEBAKO_PACKAGE_PATH"']
        end
  child = IO.popen(cmd, &:read).strip
  puts "CHILD_ENV=#{child}"
when '--nested'
  out = IO.popen([ARGV[1], ARGV[2]], err: %i[child out], &:read)
  status = $?
  puts "PKG=#{ENV['TEBAKO_PACKAGE_PATH']}"
  puts "VERSION=#{VERSION}"
  puts "NESTED_PKG=#{field(out, 'PKG')}"
  puts "NESTED_VERSION=#{field(out, 'VERSION')}"
  puts "NESTED_STATUS=#{status.exitstatus.inspect}/#{status.termsig.inspect}"
  puts "NESTED_RAW=#{out.gsub("\n", ' | ')}"
else
  puts "PKG=#{ENV['TEBAKO_PACKAGE_PATH']}"
  puts "VERSION=#{VERSION}"
end
