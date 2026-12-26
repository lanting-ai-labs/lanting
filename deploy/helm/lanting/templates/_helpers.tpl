{{- define "lanting.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "lanting.fullname" -}}
{{- printf "%s-%s" .Release.Name (include "lanting.name" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}
