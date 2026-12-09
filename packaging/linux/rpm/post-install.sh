#!/bin/sh
# RPM 安装后脚本：建立 /usr/bin 命令软链，指向 /opt 下的程序目录。
ln -sfn /opt/pure-clash/pure-clash /usr/bin/pure-clash
