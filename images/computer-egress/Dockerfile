FROM python:3.13-slim
COPY proxy.py /app/proxy.py
USER 65534:65534
EXPOSE 3128
ENTRYPOINT ["python", "/app/proxy.py"]
