using System;
using System.IO;
using System.Windows.Forms;
class Fixture {
  [STAThread] static void Main(string[] args) {
    var form = new Form {Text=args[0],Width=460,Height=260};
    var field = new TextBox {AccessibleName="City",Left=20,Top=30,Width=250};
    var preview = new Button {Text="Preview",Left=20,Top=85,Width=150,Height=42};
    field.TextChanged += delegate {File.AppendAllText(args[0]+".typing",Form.ActiveForm==form?"active":"background");};
    preview.Click += delegate {File.AppendAllText(args[0]+".events",field.Text+"|");};
    form.Controls.Add(field);
    form.Controls.Add(preview);
    form.Shown += delegate {form.Activate();};
    var timer = new Timer { Interval=45000 };
    timer.Tick += delegate {form.Close();};
    timer.Start();
    Application.Run(form);
  }
}
