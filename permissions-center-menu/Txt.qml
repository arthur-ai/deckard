import QtQuick
import qs.Commons
import qs.Commons as Commons

// Plain text in the plugin's font: never rich text, since most of what is
// shown comes from agent logs, the policy file or a model's answer.
Text {
  textFormat: Text.PlainText
  color: Commons.Color.foreground
  font.family: Style.font.family
  font.pixelSize: Style.font.body
}
